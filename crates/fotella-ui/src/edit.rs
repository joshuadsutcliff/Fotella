//! The lightbox's edit seam.
//!
//! The gallery owns the interaction: an exposure slider whose preview is
//! rendered with [`fotella_edit::apply`], one undo journal entry per
//! gesture, undo and redo buttons, an export button, and album export.
//! Every export carries a [`MetadataChoice`]. Everything that touches a
//! file sits behind [`EditStore`], which `fotella-app` supplies, the same
//! way [`Loader`](crate::loader::Loader) keeps decode out of this crate. That
//! keeps the user's legacy sidecar and the export codecs out of the UI layer.

use std::path::{Path, PathBuf};

use fotella_core::durable::Durability;
use fotella_edit::{EditStack, FocalBw, Glow, GraduatedTint, OpKind, SoftFocus};

/// Whether an export keeps the source photo's EXIF and XMP or writes pixels
/// only. Keep is the default: losing a date, camera and location by accident
/// is worse than keeping them, and stripping is a deliberate choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MetadataChoice {
    #[default]
    Keep,
    Strip,
}

/// An export that wrote its file: where, and whether the folder write was
/// confirmed durable. `Unconfirmed` means the file exists, and the sync of its
/// folder after the rename failed, so a crash could still lose the name.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportedFile {
    pub path: PathBuf,
    pub durability: Durability,
}

impl ExportedFile {
    /// A file whose folder write was confirmed.
    pub fn confirmed(path: PathBuf) -> ExportedFile {
        ExportedFile {
            path,
            durability: Durability::Confirmed,
        }
    }
}

/// What the user is told beyond "exported" when the folder write was not
/// confirmed. Empty for `Confirmed`, so today's text is unchanged.
pub fn durability_note(durability: &Durability) -> String {
    match durability {
        Durability::Confirmed => String::new(),
        Durability::Unconfirmed(reason) => {
            format!(" (the file exists, but the folder write was not confirmed: {reason})")
        }
    }
}

/// One Export dialog export: where it goes and how it is written.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportRequest {
    /// Resize, quality, watermark, numbering and the folder name.
    pub options: fotella_export::ExportOptions,
    /// The export location; the files go to `<location>/<folder_name>/`.
    pub location: PathBuf,
    /// This photo's 1-based place in the selection, for numbering.
    pub index: usize,
}

/// One Export as HTML Page: the photos' pages go to `<location>/<folder>/`,
/// or `<folder>-2` and so on when that folder exists.
#[derive(Debug, Clone, PartialEq)]
pub struct HtmlExportRequest {
    /// The page title.
    pub title: String,
    /// The page layout.
    pub template: fotella_export::html::HtmlTemplate,
    /// The long edge of the files in `images/`, in pixels.
    pub long_edge: u32,
    /// The export location.
    pub location: PathBuf,
    /// The folder name under the location.
    pub folder: String,
}

/// What an Export as HTML Page wrote.
#[derive(Debug, Clone, PartialEq)]
pub struct HtmlExported {
    /// The folder created.
    pub dir: PathBuf,
    /// Its `index.html`.
    pub index: PathBuf,
    /// How many photos it holds.
    pub photos: usize,
}

/// Reads, saves and exports a photo's non-destructive edit stack.
///
/// `load` and `save` run on the UI thread when the lightbox opens a photo or
/// commits an edit, so they must be a small file read or write. `export`
/// decodes and renders at full resolution and runs on its own thread.
pub trait EditStore: Send + Sync + 'static {
    /// Hash of the complete current record file for `photo`, if readable.
    /// Stores without a record-file hash can leave the default in place.
    fn record_hash(&self, _photo: &Path) -> Option<u64> {
        None
    }
    /// The stored stack for `photo`, with its undo journal, or an empty stack
    /// if the photo has never been edited.
    fn load(&self, photo: &Path) -> Result<EditStack, String>;
    /// Persist `stack`, journal included, for `photo`.
    fn save(&self, photo: &Path, stack: &EditStack) -> Result<(), String>;
    /// Render `stack` over `photo` at full resolution and write it to a new
    /// file, never over an existing one, with or without the source's
    /// metadata. A metadata failure under [`MetadataChoice::Keep`] is an error,
    /// never a silent strip. Returns the path written.
    fn export(
        &self,
        photo: &Path,
        stack: &EditStack,
        metadata: MetadataChoice,
    ) -> Result<PathBuf, String>;
    /// Export `photo` with whatever record is saved for it, at full
    /// resolution. A store whose records can be of another render version
    /// overrides this to dispatch on the stored version; the default loads
    /// the version 1 stack and calls [`EditStore::export`].
    fn export_saved(&self, photo: &Path, metadata: MetadataChoice) -> Result<PathBuf, String> {
        self.load(photo)
            .and_then(|stack| self.export(photo, &stack, metadata))
    }
    /// [`EditStore::export`] with the durability of the folder write. A store
    /// that can tell overrides this; the default reports `Confirmed`.
    fn export_reported(
        &self,
        photo: &Path,
        stack: &EditStack,
        metadata: MetadataChoice,
    ) -> Result<ExportedFile, String> {
        self.export(photo, stack, metadata)
            .map(ExportedFile::confirmed)
    }
    /// [`EditStore::export_saved`] with the durability of the folder write.
    fn export_saved_reported(
        &self,
        photo: &Path,
        metadata: MetadataChoice,
    ) -> Result<ExportedFile, String> {
        self.export_saved(photo, metadata)
            .map(ExportedFile::confirmed)
    }
    /// File > Export Picture to Folder: render `photo` with its edits (the
    /// open `stack` when the Edit screen has one, else the saved record) into
    /// `<location>/<folder>/` under the request's options. Never over an
    /// existing file: a taken name gets the next free `-2`, `-3` suffix. The
    /// default refuses, so a store that cannot do it says so.
    fn export_to_folder(
        &self,
        _photo: &Path,
        _stack: Option<&EditStack>,
        _metadata: MetadataChoice,
        _request: &ExportRequest,
    ) -> Result<ExportedFile, String> {
        Err("This store cannot export to a folder with options".into())
    }
    /// File > E-mail: render each photo with its saved edits, shrunk to
    /// `long_edge` (never enlarged; `None` keeps the size) at JPEG `quality`,
    /// into a fresh `fotella-email-<timestamp>` folder under the system temp
    /// directory, under the photos' own names. Returns the files in the order
    /// of `photos`. Never touches the originals. Metadata is stripped: a
    /// mailed copy should not carry the camera's location.
    fn prepare_email(
        &self,
        photos: &[PathBuf],
        long_edge: Option<u32>,
        quality: u8,
    ) -> Result<Vec<PathBuf>, String> {
        prepare_email_in(self, &std::env::temp_dir(), photos, long_edge, quality)
    }
    /// Folder > Export as HTML Page: render each `(photo, caption)` with its
    /// saved edits and write the site into a new folder (see
    /// [`HtmlExportRequest`]). Never over an existing file or folder. The
    /// default refuses.
    fn export_html(
        &self,
        _photos: &[(PathBuf, String)],
        _request: &HtmlExportRequest,
    ) -> Result<HtmlExported, String> {
        Err("This store cannot export an HTML page".into())
    }
    /// Create > Make a Poster: render `photo` with its saved edits, cut it into
    /// the grid of `settings` and write the JPEG tiles beside it (see
    /// [`fotella_export::poster`]). Returns the tiles written. Never replaces a
    /// file. The default refuses.
    fn make_poster(
        &self,
        _photo: &Path,
        _settings: &fotella_export::poster::PosterSettings,
    ) -> Result<Vec<PathBuf>, String> {
        Err("This store cannot make a poster".into())
    }
    /// File > Save a Copy: write `<stem>-001.<ext>` beside `photo` with the
    /// saved edits baked in. Never touches `photo`. The default refuses.
    fn save_copy(&self, _photo: &Path) -> Result<PathBuf, String> {
        Err("This store cannot save a copy".into())
    }
    /// File > Save As, the platform's save dialog: the chosen path, or `None`
    /// when the user cancelled. The platform confirms any replacement.
    fn save_as_dialog(&self, _photo: &Path) -> Result<Option<PathBuf>, String> {
        Err("No file dialog is available".into())
    }
    /// File > Save As: write the baked photo to `dest`, replacing an existing
    /// file only when `replace` (the platform confirmed). Never `photo`.
    fn save_as(&self, _photo: &Path, _dest: &Path, _replace: bool) -> Result<PathBuf, String> {
        Err("This store cannot save as".into())
    }
    /// File > Save in place, with a backup of the first original. Returns
    /// the backup path. The default refuses.
    fn save_in_place(&self, _photo: &Path) -> Result<PathBuf, String> {
        Err("This store cannot save over the original".into())
    }
    /// File > Revert / Undo Save: restore the first original and its edits.
    fn revert_saved(&self, _photo: &Path) -> Result<PathBuf, String> {
        Err("This store keeps no saved originals".into())
    }
    /// Whether `photo` has a saved original to revert to.
    fn has_saved_original(&self, _photo: &Path) -> bool {
        false
    }
    /// The stored record for `photo`, of whichever render version it was
    /// saved under. The lightbox previews a version 2 record through the
    /// instrumented executor. The default is the version 1 stack `load` reads.
    fn load_record(&self, photo: &Path) -> Result<fotella_edit::StackRecord, String> {
        self.load(photo).map(fotella_edit::StackRecord::V1)
    }
    /// Save a record of either render version for `photo`. The default refuses.
    fn save_record(&self, photo: &Path, record: &fotella_edit::StackRecord) -> Result<(), String> {
        let _ = (photo, record);
        Err("this store cannot save a version 2 record".to_string())
    }
    /// The backend the settings request, for the store's later jobs. A store
    /// that records no backend report ignores it.
    fn set_backend(&self, _request: fotella_core::ComputeBackend) {}
    /// The nodes of the store's last export, as its executor recorded them.
    fn last_backend_record(&self) -> Option<fotella_core::backend::BackendRecord> {
        None
    }
}

/// One photo's outcome in an album export.
#[derive(Debug, Clone, PartialEq)]
pub struct AlbumResult {
    pub photo: PathBuf,
    pub metadata: MetadataChoice,
    /// The file written, or why this photo was not exported.
    pub outcome: Result<PathBuf, String>,
    /// Whether the written file's folder write was confirmed. `Confirmed`
    /// when `outcome` is an error, where there is no file to qualify.
    pub durability: Durability,
}

/// Export every photo in `plan` with its own edits and its own metadata
/// choice. A failure is recorded and the run moves on to the next photo, so
/// one bad file never costs the rest of the album.
pub fn export_album(store: &dyn EditStore, plan: &[(PathBuf, MetadataChoice)]) -> Vec<AlbumResult> {
    plan.iter()
        .map(|(photo, metadata)| {
            let done = store.export_saved_reported(photo, *metadata);
            let (outcome, durability) = match done {
                Ok(file) => (Ok(file.path), file.durability),
                Err(e) => (Err(e), Durability::Confirmed),
            };
            AlbumResult {
                photo: photo.clone(),
                metadata: *metadata,
                outcome,
                durability,
            }
        })
        .collect()
}

/// File > Export Picture to Folder: export every photo in `plan` to
/// `<location>/<folder>/` under `options`, numbering them in plan order when
/// `options.numbering` is on. `open` is the Edit screen's open stack, for a
/// one-photo plan. A failure is recorded and the run moves on.
pub fn export_to_folder_batch(
    store: &dyn EditStore,
    plan: &[(PathBuf, MetadataChoice)],
    open: Option<&EditStack>,
    options: &fotella_export::ExportOptions,
    location: &Path,
) -> Vec<AlbumResult> {
    plan.iter()
        .enumerate()
        .map(|(n, (photo, metadata))| {
            let request = ExportRequest {
                options: options.clone(),
                location: location.to_path_buf(),
                index: n + 1,
            };
            let stack = if plan.len() == 1 { open } else { None };
            let (outcome, durability) =
                match store.export_to_folder(photo, stack, *metadata, &request) {
                    Ok(file) => (Ok(file.path), file.durability),
                    Err(e) => (Err(e), Durability::Confirmed),
                };
            AlbumResult {
                photo: photo.clone(),
                metadata: *metadata,
                outcome,
                durability,
            }
        })
        .collect()
}

/// [`EditStore::prepare_email`] under `base` instead of the system temp
/// directory. The folder is claimed with `create_dir`, so it is always new:
/// `fotella-email-<unix millis>`, with `-2`, `-3` if that name is taken.
pub fn prepare_email_in<S: EditStore + ?Sized>(
    store: &S,
    base: &Path,
    photos: &[PathBuf],
    long_edge: Option<u32>,
    quality: u8,
) -> Result<Vec<PathBuf>, String> {
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let mut name = format!("fotella-email-{millis}");
    let mut n = 1;
    loop {
        match std::fs::create_dir(base.join(&name)) {
            Ok(()) => break,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 1000 => {
                n += 1;
                name = format!("fotella-email-{millis}-{n}");
            }
            Err(e) => return Err(format!("{}: {e}", base.join(&name).display())),
        }
    }
    let options = fotella_export::ExportOptions {
        resize_long_edge: long_edge,
        jpeg_quality: quality,
        folder_name: name.clone(),
        ..Default::default()
    };
    let mut files = Vec::with_capacity(photos.len());
    for (i, photo) in photos.iter().enumerate() {
        let request = ExportRequest {
            options: options.clone(),
            location: base.to_path_buf(),
            index: i + 1,
        };
        match store.export_to_folder(photo, None, MetadataChoice::Strip, &request) {
            Ok(file) => files.push(file.path),
            Err(e) => {
                let _ = std::fs::remove_dir_all(base.join(&name));
                let what = photo
                    .file_name()
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                return Err(format!("{what}: {e}"));
            }
        }
    }
    Ok(files)
}

/// Set as Desktop: render `photo` with its saved edits, at its own size, to
/// `dir/fotella-desktop-<unix millis>.jpg` and return that path. The folder is
/// created if missing. Nothing else in `dir` is touched: the caller removes the
/// previous picture once the system has switched to this one. The name is
/// always new (`-2`, `-3` if that millisecond is taken). Metadata is stripped.
pub fn prepare_desktop_in<S: EditStore + ?Sized>(
    store: &S,
    dir: &Path,
    photo: &Path,
) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let mut stem = format!("fotella-desktop-{millis}");
    let mut n = 1;
    while dir.join(format!("{stem}.jpg")).exists() {
        n += 1;
        stem = format!("fotella-desktop-{millis}-{n}");
    }
    // The export claims a fresh work folder beside the target, then the
    // finished file moves out of it, so a half-written picture never has the
    // final name.
    let work = format!(".{stem}-work");
    let request = ExportRequest {
        options: fotella_export::ExportOptions {
            jpeg_quality: fotella_export::JPEG_QUALITY_AUTOMATIC,
            folder_name: work.clone(),
            numbering: true,
            ..Default::default()
        },
        location: dir.to_path_buf(),
        index: 1,
    };
    let result = store
        .export_to_folder(photo, None, MetadataChoice::Strip, &request)
        .and_then(|file| {
            let to = dir.join(format!("{stem}.jpg"));
            std::fs::rename(&file.path, &to)
                .map(|()| to)
                .map_err(|e| format!("{}: {e}", file.path.display()))
        });
    let _ = std::fs::remove_dir_all(dir.join(&work));
    result
}

/// One step of a scripted edit run, for verifying the edit path end to end
/// without a person at the mouse. The script runs against the first photo
/// unless it starts with [`EditStep::Open`].
///
/// The library shell verbs (`folder`, `search`, `rotate`, `hold`, `clear`,
/// `library`) drive the same handlers as the shell's controls, so the left
/// panel, the search field, the rotate buttons and the photo tray can be
/// checked headlessly too. The Edit screen verbs (`open`, `tab`, `back`,
/// `edit`) do the same for the Edit screen, and `stay` ends a script with the
/// window left open, for screenshots.
#[derive(Debug, Clone, PartialEq)]
pub enum EditStep {
    /// Open the lightbox on this item; later steps act on it.
    Open(usize),
    /// Print the stored exposure, the journal length and the preview's mean.
    Show,
    /// Move the exposure slider to this many stops and release it.
    Exposure(f32),
    /// Press Undo.
    Undo,
    /// Press Redo.
    Redo,
    /// Press Export and wait for the file to be written.
    Export,
    /// Set the "Keep metadata" toggle: `metadata=keep` or `metadata=strip`.
    Metadata(MetadataChoice),
    /// Mark item n to have its metadata stripped on export.
    Mark(usize),
    /// Clear item n's strip mark.
    Unmark(usize),
    /// Press Export Album and wait for every file, printing one line each.
    Album,
    /// Select folder n in the left panel (`folder=<n>`), scrolling the grid
    /// to it as the legacy app does, or clear the selection (`folder=all`).
    Folder(Option<usize>),
    /// Type this into the search field; `search=` clears it.
    Search(String),
    /// Save this caption for the open photo through the metadata store
    /// (`caption=<text>`); `caption=` clears it. The script splits on commas,
    /// so a caption cannot hold one.
    Caption(String),
    /// Replace the open photo's keywords through the metadata store
    /// (`keywords=<a>;<b>`, separated by semicolons because the script
    /// splits on commas); `keywords=` clears them.
    Keywords(Vec<String>),
    /// Create an album with this title through the album book
    /// (`album-title=<text>`) and add the open photo, if one is open, to it.
    /// A later `album-description` and `album-title` apply to this album.
    AlbumTitle(String),
    /// Set the description of the album the script made last
    /// (`album-description=<text>`).
    AlbumDescription(String),
    /// Set the open photo's text box to this string as one undoable edit,
    /// stored in the photo's edit stack (`text=<text>`).
    Text(String),
    /// Press Rotate Left (`rotate=left`) or Rotate Right (`rotate=right`) on
    /// the current photo.
    Rotate(RotateDir),
    /// Press Flip Horizontal (`fliph`) or Flip Vertical (`flipv`) on the open
    /// photo.
    Flip(FlipDir),
    /// Press Hold: keep the current photo in the photo tray.
    Hold,
    /// Press Clear: empty the photo tray.
    Clear,
    /// Print the library shell's state: folders, what the lightbox shows,
    /// the tray, and the current photo's rotation.
    Library,
    /// Switch the Edit screen's sidebar to this tab
    /// (`tab=basic|tuning|effects`).
    Tab(EditTab),
    /// Press Back to Library: leave the Edit screen for the grid.
    Back,
    /// Print the Edit screen's state: the tab, which of its controls are
    /// enabled and which are disabled, and why.
    Edit,
    /// End the script and leave the window open instead of exiting.
    Stay,
    /// Turn the toolbar settings menu's button labels on or off
    /// (`labels=on|off`), saving the preference as the menu does.
    Labels(bool),
    /// Turn file-name captions under the thumbnails on or off
    /// (`captions=on|off`), saving the preference as the menu does.
    Captions(bool),
    /// Print the presentation preferences and the current metrics.
    Prefs,
    /// Resize the window (`window=1280x800`), or go full screen
    /// (`window=full`), and wait for the resize to land.
    Window(WindowStep),
    /// Save a screenshot of the window to this path once the screen has
    /// settled (`screenshot=<path>`).
    Screenshot(std::path::PathBuf),
    /// `perf` prints the performance settings, what is running now and the
    /// thumbnail cache's usage; `perf=<key>:<value>` changes one setting as the
    /// Performance panel does, applying it and saving it, then prints.
    Perf(Option<PerfSet>),
    /// Open or close the settings panel (`panel=open|close`).
    Panel(bool),
    /// `menu` prints which menu is open and the menu bar's geometry;
    /// `menu=<file|edit|view|folder|picture|create|tools|help|settings>`
    /// presses that title as a click does, and `menu=none` closes the open
    /// menu. Then prints.
    Menu(Option<String>),
    /// `pointer` prints the state real pointer and key input change, for
    /// `scripts/pointer-proof.py`: the open menu, a right-click menu's
    /// target and placement, the focus, the selection, the grid's scroll and
    /// the focus cell's span, the search, the empty state's action, and
    /// where the first thumbnails, the first folder header, the first rail
    /// row and the empty state's button sit in the window.
    Pointer,
    /// Keep the window open and idle for this many milliseconds
    /// (`wait=<ms>`), then carry on with the script. Real input arriving in
    /// the meantime is handled as usual.
    Wait(u64),
    /// Move one of the Edit screen's sliders to this value and release it:
    /// `filllight=`, `highlights=`, `shadows=`, `colortemperature=`,
    /// `sharpen=`, `sepia=` or `saturation=`, within the op's bounds.
    Set(OpKind, f32),
    /// Choose the Tint colour and move its amount slider
    /// (`tint=<rrggbb>:<amount>`).
    Tint([u8; 3], f32),
    /// Choose the Filtered B&W filter colour and move its amount slider
    /// (`filteredbw=<rrggbb>:<amount>`).
    FilteredBw([u8; 3], f32),
    /// Set the Focal B&W shape and move its amount slider
    /// (`focalbw=<amount>:<size>:<sharpness>:<cx>:<cy>`).
    FocalBw(f32, f32, f32, f32, f32),
    /// Set the Soft Focus shape and move its amount slider
    /// (`softfocus=<amount>:<size>:<sharpness>:<cx>:<cy>`).
    SoftFocus(f32, f32, f32, f32, f32),
    /// Set the Glow radius and move its intensity slider
    /// (`glow=<intensity>:<radius>`).
    Glow(f32, f32),
    /// Set the Graduated Tint colour and shape and move its amount slider
    /// (`graduatedtint=<rrggbb>:<amount>:<shade>:<feather>:<split>`).
    GraduatedTint([u8; 3], f32, f32, f32, f32),
    /// Move the Film Grain slider (`filmgrain=<amount>`), optionally fixing
    /// the seed first (`filmgrain=<amount>:<seed>`) so a run is repeatable.
    Grain(f32, Option<u64>),
    /// Arm the neutral colour picker and click the photo at this point,
    /// each coordinate a fraction of the shown photo (`neutral=<x>:<y>`).
    Neutral(f32, f32),
    /// Press a slider's reset, back to the op's neutral (`reset=<op key>`).
    Reset(OpKind),
    /// Press an effect tile by its key (`effect=sepia`, `effect=bw`, ...).
    Effect(usize),
    /// Move a slider and hold it, not released (`drag=<op key>:<value>`):
    /// the preview renders at drag size and nothing is saved until a later
    /// step releases it, as Undo, another slider or leaving the photo does.
    Drag(OpKind, f32),
    /// Save the photo tray (else the open photo, else every photo) as a PDF
    /// print job, without waiting for it
    /// (`print-pdf=<path>:<template>:<paper>:<dpi>`). The path may hold
    /// colons; the template and the paper may too (`multi_up:2x2`,
    /// `custom:612x792`), so the step parses from the right.
    PrintPdf {
        path: std::path::PathBuf,
        template: fotella_print::layout::PrintTemplate,
        paper: fotella_print::layout::PaperSize,
        dpi: u32,
    },
    /// Send the same photos to the default print destination
    /// (`print-spool=<template>:<paper>`), 300 DPI, one copy.
    PrintSpool {
        template: fotella_print::layout::PrintTemplate,
        paper: fotella_print::layout::PaperSize,
    },
    /// Export the same photos as a collage PDF without waiting
    /// (`collage=<mode>:<paper>:<dpi>:<out_path>`). The mode token takes
    /// `CollageMode::parse`'s default parameters; the path is the rest.
    Collage {
        mode: fotella_print::collage::CollageMode,
        paper: fotella_print::layout::PaperSize,
        dpi: u32,
        path: std::path::PathBuf,
    },
    /// Cancel the newest output job (`cancel-output`).
    CancelOutput,
    /// Hold the script until the newest output job is terminal
    /// (`output-wait`), printing an `OUTPUT` line per state change and one
    /// with its outcome.
    OutputWait,
}

/// The ops a `<key>=<value>` step sets through a slider.
const SLIDERS: [OpKind; 7] = [
    OpKind::FillLight,
    OpKind::Highlights,
    OpKind::Shadows,
    OpKind::ColorTemperature,
    OpKind::Sharpen,
    OpKind::Sepia,
    OpKind::Saturation,
];

/// The script's keys for the Edit screen's effect tiles, in tile order.
pub const EFFECT_KEYS: [&str; 36] = [
    "sharpen",
    "sepia",
    "bw",
    "warmify",
    "filmgrain",
    "tint",
    "saturation",
    "softfocus",
    "glow",
    "filteredbw",
    "focalbw",
    "graduatedtint",
    "invert",
    "posterize",
    "infrared",
    "heatmap",
    "duotone",
    "lomo",
    "holga",
    "hdr",
    "orton",
    "sixties",
    "crossprocess",
    "cinemascope",
    "vignette",
    "pixelate",
    "border",
    "polaroid",
    "dropshadow",
    "museummatte",
    "pencilsketch",
    "neon",
    "comicbook",
    "boost",
    "soften",
    "focalzoom",
];

/// `v` as a value within `kind`'s bounds.
fn bounded(kind: OpKind, v: &str) -> Result<f32, String> {
    let b = kind
        .bounds()
        .ok_or_else(|| format!("{} is not a slider", kind.key()))?;
    v.parse::<f32>()
        .ok()
        .and_then(|x| b.check(kind.key(), x).ok())
        .ok_or_else(|| format!("bad {} {v}; want {} to {}", kind.key(), b.min, b.max))
}

/// `rrggbb` as an sRGB colour.
fn hex_colour(v: &str) -> Result<[u8; 3], String> {
    let byte = |i: usize| v.get(i..i + 2).and_then(|s| u8::from_str_radix(s, 16).ok());
    match (v.len(), byte(0), byte(2), byte(4)) {
        (6, Some(r), Some(g), Some(b)) => Ok([r, g, b]),
        _ => Err(format!("bad colour {v}; want rrggbb")),
    }
}

/// `x:y`, each a fraction of the shown photo.
fn point(v: &str) -> Result<(f32, f32), String> {
    v.split_once(':')
        .and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?)))
        .filter(|&(x, y): &(f32, f32)| (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y))
        .ok_or_else(|| format!("bad point {v}; want x:y, each 0 to 1"))
}

/// One performance setting change, as `perf=<key>:<value>` writes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PerfSet {
    /// `backend:auto|cpu|gpu`.
    Backend(fotella_core::ComputeBackend),
    /// `budget:<MiB>`, or `budget:default` for the machine default.
    Budget(Option<u64>),
    /// `workers:<n>`, or `workers:default`.
    Workers(Option<usize>),
}

impl PerfSet {
    fn parse(v: &str) -> Result<PerfSet, String> {
        use fotella_core::ComputeBackend;
        let positive = |n: &str| n.parse::<u64>().ok().filter(|&n| n > 0);
        match v.split_once(':') {
            Some(("backend", "auto")) => Ok(PerfSet::Backend(ComputeBackend::Auto)),
            Some(("backend", "cpu")) => Ok(PerfSet::Backend(ComputeBackend::Cpu)),
            Some(("backend", "gpu")) => Ok(PerfSet::Backend(ComputeBackend::Gpu)),
            Some(("budget", "default")) => Ok(PerfSet::Budget(None)),
            Some(("workers", "default")) => Ok(PerfSet::Workers(None)),
            Some(("budget", n)) => positive(n)
                .map(|n| PerfSet::Budget(Some(n)))
                .ok_or_else(|| format!("bad budget {n}; want a whole number of MiB above 0")),
            Some(("workers", n)) => positive(n)
                .map(|n| PerfSet::Workers(Some(n as usize)))
                .ok_or_else(|| format!("bad workers {n}; want a whole number above 0")),
            _ => Err(format!(
                "bad perf setting {v}; want backend:auto|cpu|gpu, budget:<MiB> or workers:<n>"
            )),
        }
    }
}

/// What a `window=` step asks for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WindowStep {
    /// Logical width and height.
    Size(f32, f32),
    /// Toggle full screen.
    Full,
}

fn on_off(v: &str) -> Result<bool, String> {
    match v {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => Err(format!("expected on or off, not {v}")),
    }
}

/// The Edit screen's sidebar tabs that have content. The legacy app 3.9 shows two
/// more effects pages after these; fotella draws them disabled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EditTab {
    #[default]
    BasicFixes,
    Tuning,
    Effects,
}

impl EditTab {
    pub const ALL: [EditTab; 3] = [EditTab::BasicFixes, EditTab::Tuning, EditTab::Effects];

    /// The tab's label, as the legacy app names it.
    pub fn label(self) -> &'static str {
        match self {
            EditTab::BasicFixes => "Basic Fixes",
            EditTab::Tuning => "Tuning",
            EditTab::Effects => "Effects",
        }
    }

    /// The script's name for the tab.
    pub fn key(self) -> &'static str {
        match self {
            EditTab::BasicFixes => "basic",
            EditTab::Tuning => "tuning",
            EditTab::Effects => "effects",
        }
    }
}

/// Which way a Rotate button turns the photo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RotateDir {
    /// Counter-clockwise, a quarter turn.
    Left,
    /// Clockwise, a quarter turn.
    Right,
}

/// Which way a Flip command mirrors the photo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlipDir {
    /// Left to right (Cmd+Shift+H).
    Horizontal,
    /// Top to bottom (Cmd+Shift+V).
    Vertical,
}

/// Split a trailing paper token off `s` (`letter`, or `custom:612x792`, whose
/// colon is inside the token). Returns what precedes it.
fn split_paper(s: &str) -> Option<(&str, fotella_print::layout::PaperSize)> {
    use fotella_print::layout::PaperSize;
    let (head, last) = s.rsplit_once(':')?;
    if let Some(paper) = PaperSize::parse(last) {
        return Some((head, paper));
    }
    let (before, kind) = head.rsplit_once(':')?;
    if kind != "custom" {
        return None;
    }
    PaperSize::parse(&format!("custom:{last}")).map(|paper| (before, paper))
}

/// Split a trailing template token off `s` (`single`, `multi_up:2x2`,
/// `contact_sheet:6x4`). Returns what precedes it, if anything.
fn split_template(s: &str) -> Option<(Option<&str>, fotella_print::layout::PrintTemplate)> {
    use fotella_print::layout::PrintTemplate;
    if s == "single" {
        return Some((None, PrintTemplate::Single));
    }
    if let Some(path) = s.strip_suffix(":single") {
        return Some((Some(path), PrintTemplate::Single));
    }
    let (head, dims) = s.rsplit_once(':')?;
    let (before, kind) = match head.rsplit_once(':') {
        Some((before, kind)) => (Some(before), kind),
        None => (None, head),
    };
    PrintTemplate::parse(&format!("{kind}:{dims}")).map(|t| (before, t))
}

fn parse_dpi(v: &str) -> Result<u32, String> {
    v.parse::<u32>()
        .ok()
        .filter(|&d| d > 0)
        .ok_or_else(|| format!("bad dpi {v}; want a whole number above 0"))
}

fn parse_print_pdf(v: &str) -> Result<EditStep, String> {
    let bad = || {
        format!("bad print-pdf {v}; want <path>:<template>:<paper>:<dpi>, e.g. out.pdf:single:letter:300")
    };
    let (rest, dpi) = v.rsplit_once(':').ok_or_else(bad)?;
    let dpi = parse_dpi(dpi)?;
    let (rest, paper) = split_paper(rest).ok_or_else(bad)?;
    let (path, template) = split_template(rest).ok_or_else(bad)?;
    match path {
        Some(p) if !p.is_empty() => Ok(EditStep::PrintPdf {
            path: p.into(),
            template,
            paper,
            dpi,
        }),
        _ => Err(bad()),
    }
}

fn parse_print_spool(v: &str) -> Result<EditStep, String> {
    let bad = || format!("bad print-spool {v}; want <template>:<paper>, e.g. single:letter");
    let (head, paper) = split_paper(v).ok_or_else(bad)?;
    match split_template(head) {
        Some((None, template)) => Ok(EditStep::PrintSpool { template, paper }),
        _ => Err(bad()),
    }
}

fn parse_collage(v: &str) -> Result<EditStep, String> {
    use fotella_print::collage::CollageMode;
    use fotella_print::layout::PaperSize;
    let bad = || format!("bad collage {v}; want <mode>:<paper>:<dpi>:<out_path>");
    let (mode, rest) = v.split_once(':').ok_or_else(bad)?;
    let mode = CollageMode::parse(mode).ok_or_else(|| format!("bad collage mode {mode}"))?;
    // A custom paper holds its own colon.
    let paper_len = match rest.strip_prefix("custom:") {
        Some(tail) => "custom:".len() + tail.find(':').ok_or_else(bad)?,
        None => rest.find(':').ok_or_else(bad)?,
    };
    let paper = PaperSize::parse(&rest[..paper_len]).ok_or_else(bad)?;
    let (dpi, path) = rest[paper_len + 1..].split_once(':').ok_or_else(bad)?;
    if path.is_empty() {
        return Err(bad());
    }
    Ok(EditStep::Collage {
        mode,
        paper,
        dpi: parse_dpi(dpi)?,
        path: path.into(),
    })
}

impl EditStep {
    /// Parse a comma separated script such as `open=1,show,exposure=1.5,export`
    /// or `metadata=keep,mark=0,mark=2,album`.
    pub fn parse_script(s: &str) -> Result<Vec<EditStep>, String> {
        s.split(',')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(|t| match t.split_once('=') {
                None if t == "show" => Ok(EditStep::Show),
                None if t == "undo" => Ok(EditStep::Undo),
                None if t == "redo" => Ok(EditStep::Redo),
                None if t == "export" => Ok(EditStep::Export),
                None if t == "album" => Ok(EditStep::Album),
                None if t == "fliph" => Ok(EditStep::Flip(FlipDir::Horizontal)),
                None if t == "flipv" => Ok(EditStep::Flip(FlipDir::Vertical)),
                None if t == "hold" => Ok(EditStep::Hold),
                None if t == "clear" => Ok(EditStep::Clear),
                None if t == "library" => Ok(EditStep::Library),
                None if t == "back" => Ok(EditStep::Back),
                None if t == "edit" => Ok(EditStep::Edit),
                None if t == "stay" => Ok(EditStep::Stay),
                None if t == "prefs" => Ok(EditStep::Prefs),
                None if t == "perf" => Ok(EditStep::Perf(None)),
                None if t == "menu" => Ok(EditStep::Menu(None)),
                None if t == "pointer" => Ok(EditStep::Pointer),
                None if t == "cancel-output" => Ok(EditStep::CancelOutput),
                None if t == "output-wait" => Ok(EditStep::OutputWait),
                Some(("print-pdf", v)) => parse_print_pdf(v),
                Some(("print-spool", v)) => parse_print_spool(v),
                Some(("collage", v)) => parse_collage(v),
                Some(("menu", v))
                    if [
                        "file", "edit", "view", "folder", "picture", "create", "tools", "help",
                        "settings", "none",
                    ]
                    .contains(&v) =>
                {
                    Ok(EditStep::Menu(Some(v.to_owned())))
                }
                Some(("menu", v)) => Err(format!("bad menu {v}")),
                Some(("wait", v)) => v
                    .parse()
                    .map(EditStep::Wait)
                    .map_err(|_| format!("bad wait {v}; want milliseconds")),
                Some(("perf", v)) => PerfSet::parse(v).map(|p| EditStep::Perf(Some(p))),
                Some(("panel", "open")) => Ok(EditStep::Panel(true)),
                Some(("panel", "close")) => Ok(EditStep::Panel(false)),
                Some(("labels", v)) => on_off(v).map(EditStep::Labels),
                Some(("captions", v)) => on_off(v).map(EditStep::Captions),
                Some(("window", "full")) => Ok(EditStep::Window(WindowStep::Full)),
                Some(("window", v)) => v
                    .split_once('x')
                    .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
                    .filter(|&(w, h): &(f32, f32)| w >= 320.0 && h >= 240.0)
                    .map(|(w, h)| EditStep::Window(WindowStep::Size(w, h)))
                    .ok_or_else(|| format!("bad window size {v}; want WxH, at least 320x240")),
                Some(("screenshot", v)) if !v.is_empty() => Ok(EditStep::Screenshot(v.into())),
                Some(("tab", v)) => EditTab::ALL
                    .into_iter()
                    .find(|tab| tab.key() == v)
                    .map(EditStep::Tab)
                    .ok_or_else(|| format!("bad tab {v}")),
                Some(("folder", "all")) => Ok(EditStep::Folder(None)),
                Some(("folder", v)) => v
                    .parse()
                    .map(|n| EditStep::Folder(Some(n)))
                    .map_err(|_| format!("bad folder {v}")),
                Some(("search", v)) => Ok(EditStep::Search(v.to_owned())),
                Some(("caption", v)) => Ok(EditStep::Caption(v.to_owned())),
                Some(("keywords", v)) => Ok(EditStep::Keywords(
                    v.split(';')
                        .map(str::trim)
                        .filter(|k| !k.is_empty())
                        .map(str::to_owned)
                        .collect(),
                )),
                Some(("album-title", v)) if !v.trim().is_empty() => {
                    Ok(EditStep::AlbumTitle(v.to_owned()))
                }
                Some(("album-title", _)) => Err("bad album-title; want a title".to_owned()),
                Some(("album-description", v)) => Ok(EditStep::AlbumDescription(v.to_owned())),
                Some(("text", v)) => Ok(EditStep::Text(v.to_owned())),
                Some(("rotate", "left")) => Ok(EditStep::Rotate(RotateDir::Left)),
                Some(("rotate", "right")) => Ok(EditStep::Rotate(RotateDir::Right)),
                Some(("open", v)) => v
                    .parse()
                    .map(EditStep::Open)
                    .map_err(|_| format!("bad index {v}")),
                Some(("mark", v)) => v
                    .parse()
                    .map(EditStep::Mark)
                    .map_err(|_| format!("bad index {v}")),
                Some(("unmark", v)) => v
                    .parse()
                    .map(EditStep::Unmark)
                    .map_err(|_| format!("bad index {v}")),
                Some(("metadata", "keep")) => Ok(EditStep::Metadata(MetadataChoice::Keep)),
                Some(("metadata", "strip")) => Ok(EditStep::Metadata(MetadataChoice::Strip)),
                Some(("exposure", v)) => v
                    .parse()
                    .map(EditStep::Exposure)
                    .map_err(|_| format!("bad exposure {v}")),
                Some(("tint", v)) => {
                    let (c, a) = v
                        .split_once(':')
                        .ok_or_else(|| format!("bad tint {v}; want rrggbb:amount"))?;
                    Ok(EditStep::Tint(hex_colour(c)?, bounded(OpKind::Tint, a)?))
                }
                Some(("filteredbw", v)) => {
                    let (c, a) = v
                        .split_once(':')
                        .ok_or_else(|| format!("bad filteredbw {v}; want rrggbb:amount"))?;
                    Ok(EditStep::FilteredBw(
                        hex_colour(c)?,
                        bounded(OpKind::FilteredBw, a)?,
                    ))
                }
                Some(("focalbw", v)) => {
                    let bad = || format!("bad focalbw {v}; want amount:size:sharpness:cx:cy");
                    let n: Vec<f32> = v
                        .split(':')
                        .map(|p| p.parse().map_err(|_| bad()))
                        .collect::<Result<_, _>>()?;
                    let [amount, size, sharpness, cx, cy] = n[..] else {
                        return Err(bad());
                    };
                    FocalBw::new(amount, size, sharpness, cx, cy).map_err(|_| bad())?;
                    Ok(EditStep::FocalBw(amount, size, sharpness, cx, cy))
                }
                Some(("softfocus", v)) => {
                    let bad = || format!("bad softfocus {v}; want amount:size:sharpness:cx:cy");
                    let n: Vec<f32> = v
                        .split(':')
                        .map(|p| p.parse().map_err(|_| bad()))
                        .collect::<Result<_, _>>()?;
                    let [amount, size, sharpness, cx, cy] = n[..] else {
                        return Err(bad());
                    };
                    SoftFocus::new(amount, size, sharpness, cx, cy).map_err(|_| bad())?;
                    Ok(EditStep::SoftFocus(amount, size, sharpness, cx, cy))
                }
                Some(("glow", v)) => {
                    let bad = || format!("bad glow {v}; want intensity:radius");
                    let n: Vec<f32> = v
                        .split(':')
                        .map(|p| p.parse().map_err(|_| bad()))
                        .collect::<Result<_, _>>()?;
                    let [intensity, radius] = n[..] else {
                        return Err(bad());
                    };
                    Glow::new(intensity, radius).map_err(|_| bad())?;
                    Ok(EditStep::Glow(intensity, radius))
                }
                Some(("graduatedtint", v)) => {
                    let bad =
                        || format!("bad graduatedtint {v}; want rrggbb:amount:shade:feather:split");
                    let p: Vec<&str> = v.split(':').collect();
                    let [c, amount, shade, feather, split] = p[..] else {
                        return Err(bad());
                    };
                    let colour = hex_colour(c)?;
                    let n: Vec<f32> = [amount, shade, feather, split]
                        .iter()
                        .map(|p| p.parse().map_err(|_| bad()))
                        .collect::<Result<_, _>>()?;
                    let [amount, shade, feather, split] = n[..] else {
                        return Err(bad());
                    };
                    GraduatedTint::new(colour, amount, shade, feather, split).map_err(|_| bad())?;
                    Ok(EditStep::GraduatedTint(
                        colour, amount, shade, feather, split,
                    ))
                }
                Some(("filmgrain", v)) => match v.split_once(':') {
                    None => Ok(EditStep::Grain(bounded(OpKind::FilmGrain, v)?, None)),
                    Some((a, s)) => Ok(EditStep::Grain(
                        bounded(OpKind::FilmGrain, a)?,
                        Some(s.parse().map_err(|_| format!("bad seed {s}"))?),
                    )),
                },
                Some(("drag", v)) => {
                    let (k, x) = v
                        .split_once(':')
                        .ok_or_else(|| format!("bad drag {v}; want <op>:<value>"))?;
                    let kind = OpKind::from_key(k)
                        .filter(|k| {
                            SLIDERS.contains(k)
                                || matches!(
                                    k,
                                    OpKind::Tint
                                        | OpKind::FilteredBw
                                        | OpKind::FocalBw
                                        | OpKind::SoftFocus
                                        | OpKind::Glow
                                        | OpKind::GraduatedTint
                                        | OpKind::FilmGrain
                                )
                        })
                        .ok_or_else(|| format!("bad drag {v}; {k} is not a slider"))?;
                    bounded(kind, x).map(|x| EditStep::Drag(kind, x))
                }
                Some(("neutral", v)) => point(v).map(|(x, y)| EditStep::Neutral(x, y)),
                Some(("reset", v)) => OpKind::from_key(v)
                    .filter(|k| {
                        SLIDERS.contains(k)
                            || matches!(
                                k,
                                OpKind::Tint
                                    | OpKind::FilteredBw
                                    | OpKind::FocalBw
                                    | OpKind::SoftFocus
                                    | OpKind::Glow
                                    | OpKind::GraduatedTint
                                    | OpKind::FilmGrain
                                    | OpKind::NeutralBalance
                                    | OpKind::Text
                                    | OpKind::Exposure
                            )
                    })
                    .map(EditStep::Reset)
                    .ok_or_else(|| format!("bad reset {v}")),
                Some(("effect", v)) => EFFECT_KEYS
                    .iter()
                    .position(|k| *k == v)
                    .map(EditStep::Effect)
                    .ok_or_else(|| format!("bad effect {v}")),
                Some((k, v)) if OpKind::from_key(k).is_some_and(|k| SLIDERS.contains(&k)) => {
                    let kind = OpKind::from_key(k).expect("checked above");
                    bounded(kind, v).map(|x| EditStep::Set(kind, x))
                }
                _ => Err(format!("unknown edit step {t}")),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_steps_parse_every_shape() {
        use fotella_print::collage::CollageMode;
        use fotella_print::layout::{PaperSize, PrintTemplate};
        let pdf = |v: &str| EditStep::parse_script(&format!("print-pdf={v}"));
        assert_eq!(
            pdf("/tmp/out.pdf:single:letter:300").unwrap(),
            [EditStep::PrintPdf {
                path: "/tmp/out.pdf".into(),
                template: PrintTemplate::Single,
                paper: PaperSize::Letter,
                dpi: 300
            }]
        );
        assert_eq!(
            pdf("out.pdf:multi_up:2x2:a4:150").unwrap(),
            [EditStep::PrintPdf {
                path: "out.pdf".into(),
                template: PrintTemplate::MultiUp { rows: 2, cols: 2 },
                paper: PaperSize::A4,
                dpi: 150
            }]
        );
        assert_eq!(
            pdf("C:\\x\\o.pdf:contact_sheet:6x4:custom:612x792:600").unwrap(),
            [EditStep::PrintPdf {
                path: "C:\\x\\o.pdf".into(),
                template: PrintTemplate::ContactSheet {
                    rows: 6,
                    cols: 4,
                    show_captions: false
                },
                paper: PaperSize::Custom {
                    width_pt: 612.0,
                    height_pt: 792.0
                },
                dpi: 600
            }]
        );
        assert_eq!(
            pdf("C:\\x:single:photo_4x6:300").unwrap(),
            [EditStep::PrintPdf {
                path: "C:\\x".into(),
                template: PrintTemplate::Single,
                paper: PaperSize::Photo4x6,
                dpi: 300
            }]
        );
        for bad in [
            "single:letter:300",
            "out.pdf:single:letter",
            "out.pdf:single:letter:0",
            "out.pdf:triple:letter:300",
            "out.pdf:single:foolscap:300",
            ":single:letter:300",
        ] {
            assert!(pdf(bad).is_err(), "{bad}");
        }

        let spool = |v: &str| EditStep::parse_script(&format!("print-spool={v}"));
        assert_eq!(
            spool("single:letter").unwrap(),
            [EditStep::PrintSpool {
                template: PrintTemplate::Single,
                paper: PaperSize::Letter
            }]
        );
        assert_eq!(
            spool("multi_up:3x3:custom:288.5x432").unwrap(),
            [EditStep::PrintSpool {
                template: PrintTemplate::MultiUp { rows: 3, cols: 3 },
                paper: PaperSize::Custom {
                    width_pt: 288.5,
                    height_pt: 432.0
                }
            }]
        );
        assert!(spool("letter").is_err());
        assert!(spool("out.pdf:single:letter").is_err());

        let collage = |v: &str| EditStep::parse_script(&format!("collage={v}"));
        assert_eq!(
            collage("mosaic:letter:300:/tmp/c.pdf").unwrap(),
            [EditStep::Collage {
                mode: CollageMode::parse("mosaic").unwrap(),
                paper: PaperSize::Letter,
                dpi: 300,
                path: "/tmp/c.pdf".into()
            }]
        );
        assert_eq!(
            collage("frame_mosaic:custom:612x792:150:C:\\x\\c.pdf").unwrap(),
            [EditStep::Collage {
                mode: CollageMode::parse("frame_mosaic").unwrap(),
                paper: PaperSize::Custom {
                    width_pt: 612.0,
                    height_pt: 792.0
                },
                dpi: 150,
                path: "C:\\x\\c.pdf".into()
            }]
        );
        for bad in [
            "sphere:letter:300:c.pdf",
            "grid:letter:300:",
            "grid:letter:300",
            "grid:foolscap:300:c.pdf",
            "grid:letter:zero:c.pdf",
        ] {
            assert!(collage(bad).is_err(), "{bad}");
        }
        assert_eq!(
            EditStep::parse_script("cancel-output,output-wait").unwrap(),
            [EditStep::CancelOutput, EditStep::OutputWait]
        );
    }

    /// The pointer acceptance script's report step parses.
    #[test]
    fn the_pointer_report_step_parses() {
        assert_eq!(
            EditStep::parse_script("pointer,wait=10,pointer").unwrap(),
            [EditStep::Pointer, EditStep::Wait(10), EditStep::Pointer]
        );
    }

    #[test]
    fn scripts_parse_and_reject_unknown_steps() {
        assert_eq!(
            EditStep::parse_script("open=2,show, exposure=1.5,undo,export").unwrap(),
            [
                EditStep::Open(2),
                EditStep::Show,
                EditStep::Exposure(1.5),
                EditStep::Undo,
                EditStep::Export
            ]
        );
        assert!(EditStep::parse_script("exposure=lots").is_err());
        assert_eq!(
            EditStep::parse_script("perf,perf=workers:2,perf=budget:16,perf=backend:gpu,perf=budget:default,panel=open")
                .unwrap(),
            [
                EditStep::Perf(None),
                EditStep::Perf(Some(PerfSet::Workers(Some(2)))),
                EditStep::Perf(Some(PerfSet::Budget(Some(16)))),
                EditStep::Perf(Some(PerfSet::Backend(fotella_core::ComputeBackend::Gpu))),
                EditStep::Perf(Some(PerfSet::Budget(None))),
                EditStep::Panel(true),
            ]
        );
        for bad in [
            "perf=workers:0",
            "perf=budget:-1",
            "perf=backend:metal",
            "perf=speed:9",
            "panel=maybe",
        ] {
            assert!(EditStep::parse_script(bad).is_err(), "{bad}");
        }
        assert_eq!(
            EditStep::parse_script("undo,redo,metadata=strip,metadata=keep,mark=0,unmark=2,album")
                .unwrap(),
            [
                EditStep::Undo,
                EditStep::Redo,
                EditStep::Metadata(MetadataChoice::Strip),
                EditStep::Metadata(MetadataChoice::Keep),
                EditStep::Mark(0),
                EditStep::Unmark(2),
                EditStep::Album
            ]
        );
        assert!(EditStep::parse_script("metadata=maybe").is_err());
        assert!(EditStep::parse_script("mark=x").is_err());
        assert_eq!(
            EditStep::parse_script("folder=1,folder=all,search=beach,search=,rotate=left,rotate=right,hold,clear,library")
                .unwrap(),
            [
                EditStep::Folder(Some(1)),
                EditStep::Folder(None),
                EditStep::Search("beach".into()),
                EditStep::Search(String::new()),
                EditStep::Rotate(RotateDir::Left),
                EditStep::Rotate(RotateDir::Right),
                EditStep::Hold,
                EditStep::Clear,
                EditStep::Library
            ]
        );
        assert_eq!(
            EditStep::parse_script("fliph,flipv").unwrap(),
            [
                EditStep::Flip(FlipDir::Horizontal),
                EditStep::Flip(FlipDir::Vertical)
            ]
        );
        assert!(EditStep::parse_script("flip=h").is_err());
        assert!(EditStep::parse_script("rotate=up").is_err());
        assert!(EditStep::parse_script("folder=x").is_err());
        assert_eq!(
            EditStep::parse_script(
                "open=3,tab=tuning,tab=effects,tab=basic,edit,back,library,stay"
            )
            .unwrap(),
            [
                EditStep::Open(3),
                EditStep::Tab(EditTab::Tuning),
                EditStep::Tab(EditTab::Effects),
                EditStep::Tab(EditTab::BasicFixes),
                EditStep::Edit,
                EditStep::Back,
                EditStep::Library,
                EditStep::Stay
            ]
        );
        assert!(EditStep::parse_script("tab=filters").is_err());
        assert_eq!(
            EditStep::parse_script(
                "filllight=0.5,highlights=-0.4,shadows=0.3,colortemperature=0.6,sharpen=1.5,sepia=0.8,\
                 saturation=1.4,tint=3c6eBe:0.7,filteredbw=dc3228:0.6,focalbw=0.8:0.3:0.5:0.5:0.5,softfocus=0.6:0.25:0.4:0.5:0.5,glow=0.65:0.35,graduatedtint=7BB4d8:0.7:0.5:0.6:0.4,filmgrain=0.5,filmgrain=0.5:42,neutral=0.25:0.75,\
                 reset=filllight,reset=neutralbalance,effect=bw,effect=graduatedtint"
            )
            .unwrap(),
            [
                EditStep::Set(OpKind::FillLight, 0.5),
                EditStep::Set(OpKind::Highlights, -0.4),
                EditStep::Set(OpKind::Shadows, 0.3),
                EditStep::Set(OpKind::ColorTemperature, 0.6),
                EditStep::Set(OpKind::Sharpen, 1.5),
                EditStep::Set(OpKind::Sepia, 0.8),
                EditStep::Set(OpKind::Saturation, 1.4),
                EditStep::Tint([0x3c, 0x6e, 0xbe], 0.7),
                EditStep::FilteredBw([0xdc, 0x32, 0x28], 0.6),
                EditStep::FocalBw(0.8, 0.3, 0.5, 0.5, 0.5),
                EditStep::SoftFocus(0.6, 0.25, 0.4, 0.5, 0.5),
                EditStep::Glow(0.65, 0.35),
                EditStep::GraduatedTint([0x7b, 0xb4, 0xd8], 0.7, 0.5, 0.6, 0.4),
                EditStep::Grain(0.5, None),
                EditStep::Grain(0.5, Some(42)),
                EditStep::Neutral(0.25, 0.75),
                EditStep::Reset(OpKind::FillLight),
                EditStep::Reset(OpKind::NeutralBalance),
                EditStep::Effect(2),
                EditStep::Effect(11),
            ]
        );
        assert_eq!(
            EditStep::parse_script("drag=shadows:-0.25,drag=filmgrain:0.5").unwrap(),
            [
                EditStep::Drag(OpKind::Shadows, -0.25),
                EditStep::Drag(OpKind::FilmGrain, 0.5)
            ]
        );
        for bad in [
            "filllight=1.5",
            "highlights=x",
            "sharpen=-1",
            "tint=red:0.5",
            "tint=3c6ebe",
            "tint=3c6ebe:2",
            "filteredbw=red:0.5",
            "filteredbw=dc3228",
            "filteredbw=dc3228:2",
            "focalbw=0.8:0.3:0.5:0.5",
            "focalbw=0.8:0.3:0.5:0.5:1.01",
            "focalbw=NaN:0.3:0.5:0.5:0.5",
            "softfocus=0.6:0.25:0.4:0.5",
            "softfocus=0.6:0.25:0.4:0.5:1.01",
            "softfocus=NaN:0.25:0.4:0.5:0.5",
            "softfocus=-0.01:0.25:0.4:0.5:0.5",
            "glow=0.65",
            "glow=0.65:0.35:0.1",
            "glow=1.01:0.35",
            "glow=0.65:NaN",
            "glow=-0.01:0.35",
            "graduatedtint=7bb4d8:0.7:0.5:0.6",
            "graduatedtint=7bb4d8:0.7:0.5:0.6:0.4:0.1",
            "graduatedtint=7bb4d8:0.7:0.5:0.6:1.01",
            "graduatedtint=7bb4d8:NaN:0.5:0.6:0.4",
            "graduatedtint=red:0.7:0.5:0.6:0.4",
            "filmgrain=0.5:x",
            "neutral=0.5",
            "neutral=2:0",
            "reset=crop",
            "effect=blur",
            "rotate=0.5",
            "drag=shadows",
            "drag=crop:0.5",
            "drag=sepia:3",
        ] {
            assert!(EditStep::parse_script(bad).is_err(), "{bad}");
        }
        assert_eq!(
            EditStep::parse_script(
                "labels=on,captions=off,prefs,window=1280x800,window=full,screenshot=/tmp/a.png"
            )
            .unwrap(),
            [
                EditStep::Labels(true),
                EditStep::Captions(false),
                EditStep::Prefs,
                EditStep::Window(WindowStep::Size(1280.0, 800.0)),
                EditStep::Window(WindowStep::Full),
                EditStep::Screenshot("/tmp/a.png".into())
            ]
        );
        for bad in [
            "labels=yes",
            "captions=",
            "window=big",
            "window=10x10",
            "screenshot=",
        ] {
            assert!(EditStep::parse_script(bad).is_err(), "{bad}");
        }
    }

    /// Records each export's choice; `bad.png` fails to load, `odd.png` fails
    /// to export.
    struct Fake(std::sync::Mutex<Vec<(PathBuf, MetadataChoice)>>);

    impl EditStore for Fake {
        fn load(&self, photo: &Path) -> Result<EditStack, String> {
            if photo.ends_with("bad.png") {
                Err("unreadable sidecar".into())
            } else {
                Ok(EditStack::new())
            }
        }
        fn save(&self, _: &Path, _: &EditStack) -> Result<(), String> {
            Ok(())
        }
        fn export(
            &self,
            photo: &Path,
            _: &EditStack,
            metadata: MetadataChoice,
        ) -> Result<PathBuf, String> {
            self.0.lock().unwrap().push((photo.to_owned(), metadata));
            if photo.ends_with("odd.png") {
                Err("no metadata".into())
            } else {
                Ok(photo.with_extension("out"))
            }
        }
    }

    #[test]
    fn album_export_keeps_going_past_failures_and_passes_each_choice() {
        use MetadataChoice::{Keep, Strip};
        let plan: Vec<(PathBuf, MetadataChoice)> = [
            ("a.png", Keep),
            ("bad.png", Strip),
            ("odd.png", Keep),
            ("d.png", Strip),
        ]
        .map(|(p, m)| (PathBuf::from(p), m))
        .into();
        let store = Fake(Default::default());
        let r = export_album(&store, &plan);
        let outcomes: Vec<_> = r.iter().map(|r| r.outcome.is_ok()).collect();
        assert_eq!(
            outcomes,
            [true, false, false, true],
            "every photo is attempted"
        );
        assert_eq!(r[3].outcome, Ok(PathBuf::from("d.out")));
        assert_eq!(
            *store.0.lock().unwrap(),
            [
                (PathBuf::from("a.png"), Keep),
                (PathBuf::from("odd.png"), Keep),
                (PathBuf::from("d.png"), Strip)
            ]
        );
        assert!(export_album(&store, &[]).is_empty());
    }

    /// A store whose exports exist but whose folder write was not confirmed.
    struct Unsynced;

    impl EditStore for Unsynced {
        fn load(&self, _: &Path) -> Result<EditStack, String> {
            Ok(EditStack::new())
        }
        fn save(&self, _: &Path, _: &EditStack) -> Result<(), String> {
            Ok(())
        }
        fn export(
            &self,
            photo: &Path,
            _: &EditStack,
            _: MetadataChoice,
        ) -> Result<PathBuf, String> {
            Ok(photo.with_extension("out"))
        }
        fn export_saved_reported(
            &self,
            photo: &Path,
            _: MetadataChoice,
        ) -> Result<ExportedFile, String> {
            Ok(ExportedFile {
                path: photo.with_extension("out"),
                durability: Durability::Unconfirmed("fsync of the folder failed".into()),
            })
        }
    }

    #[test]
    fn an_unconfirmed_folder_write_is_displayed_as_itself() {
        let note = durability_note(&Durability::Unconfirmed(
            "fsync of the folder failed".into(),
        ));
        assert!(note.contains("the file exists"), "{note}");
        assert!(note.contains("folder write was not confirmed"), "{note}");
        assert!(note.contains("fsync of the folder failed"), "{note}");
        assert_eq!(durability_note(&Durability::Confirmed), "");
    }

    #[test]
    fn album_export_carries_each_files_durability_and_defaults_to_confirmed() {
        let plan = [(PathBuf::from("a.png"), MetadataChoice::Keep)];
        let r = export_album(&Unsynced, &plan);
        assert_eq!(r[0].outcome, Ok(PathBuf::from("a.out")));
        assert_eq!(
            r[0].durability,
            Durability::Unconfirmed("fsync of the folder failed".into())
        );
        let plain = export_album(&Fake(Default::default()), &plan);
        assert_eq!(plain[0].durability, Durability::Confirmed);
    }
}
