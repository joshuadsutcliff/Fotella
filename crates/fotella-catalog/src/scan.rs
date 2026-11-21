//! In-place folder scanner with an exclusion list.
//!
//! The ratified design (section 1) requires that fotella "indexes folders in
//! place": it records where photos already live and never moves or copies them.
//! The legacy app itself has a folder exclusion list and scan modes (dossier section
//! 6); this is the Rust equivalent.
//!
//! The scanner walks a root directory, yields every recognised photo with its
//! size and mtime, and skips any directory whose name is on the exclusion list.
//! Whether a file is media is decided by [`admit`]: the extension first, then a
//! bounded read of the file head, so an extensionless or mislabelled photo is
//! admitted and a text file named `.jpg` stays admitted by name as before.
//! The legacy app's own working directories (`#db3`, `#cache`, `#tmp`) are
//! excluded by default so a migrated library does not index its scratch space
//! as if it were photos.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use walkdir::WalkDir;

use crate::error::{CatalogError, Result};
use crate::import::is_staging_name;
use crate::library::ROOT_MARKER_NAME;
use fotella_image::{DecodeCapability, DetectedKind, MediaKind};

/// Name of the marker file that identifies a fotella export directory.
///
/// Mirrors `fotella_export::EXPORT_MARKER_NAME`. It is duplicated here rather
/// than taken as a dependency on `fotella-export`: the catalog scanner is a
/// foundation crate and `fotella-export` sits above it, so depending upward
/// would invert the layering (and risk a cycle). The round-6 contract fixes
/// both the name and the marker's first line, so the constant is stable.
const EXPORT_MARKER_NAME: &str = ".fotella-exports";

/// Marker name written by this product before it was renamed to Fotella.
/// Mirrors `fotella_export::LEGACY_EXPORT_MARKER_NAME`, duplicated for the same
/// layering reason as the current name. Export directories that already exist on
/// disk carry this one, so detection must accept both or every earlier export
/// folder becomes visible to the scan.
const LEGACY_EXPORT_MARKER_NAME: &str = ".grainfold-exports";

/// The exact first line the marker file must carry to count as an export
/// directory. The marker's full contents are `fotella-exports v1\n`; we match
/// only the first line so a future writer may append further lines (a version
/// block, a timestamp) without breaking detection.
const EXPORT_MARKER_FIRST_LINE: &str = "fotella-exports v1";

/// First line of the legacy marker's contents, kept so earlier export
/// directories are still recognised after the rename.
const LEGACY_EXPORT_MARKER_FIRST_LINE: &str = "grainfold-exports v1";

/// True only if `dir` is a fotella export directory, identified by the marker
/// file it contains rather than by its name.
///
/// A directory is an export directory when it contains a readable file named
/// `.fotella-exports` whose first line is exactly `fotella-exports v1`. A
/// directory that merely has the name `fotella-exports` but no valid marker
/// is NOT an export directory and returns `false`, so a user's own unrelated
/// folder of that name is still scanned normally (council decision, Sol's
/// refinement).
///
/// # Failure behaviour: fail OPEN
///
/// If the marker is absent, unreadable (a permissions error), not valid UTF-8,
/// empty, or its first line does not match, this returns `false`: the directory
/// is treated as ordinary and will be scanned.
///
/// The council framed the choice explicitly. Failing CLOSED (treating a
/// directory as an export directory, and therefore skipping it, whenever the
/// marker cannot be confirmed) would hide a user's photos the moment a marker
/// went unreadable or got truncated. Failing OPEN keeps those photos visible;
/// the only cost is that a genuine export directory with a corrupted marker is
/// re-scanned, which at worst re-introduces the duplicate-export bug for that
/// one damaged directory. Hiding a user's real photos is the worse outcome, so
/// detection fails open. This function therefore never returns an error and
/// never panics on I/O; every failure path resolves to `false`.
pub fn is_export_directory(dir: &Path) -> bool {
    marker_matches(dir, EXPORT_MARKER_NAME, EXPORT_MARKER_FIRST_LINE)
        || marker_matches(
            dir,
            LEGACY_EXPORT_MARKER_NAME,
            LEGACY_EXPORT_MARKER_FIRST_LINE,
        )
}

/// True when `dir` holds a marker named `name` whose first line is `first_line`.
///
/// Every failure resolves to `false`, which leaves the caller's OR above failing
/// open: a missing, unreadable or truncated marker is not an export directory, so
/// a user's photos stay visible.
fn marker_matches(dir: &Path, name: &str, first_line: &str) -> bool {
    let marker = dir.join(name);
    // read_to_string fails (returning Err, hence `false`) on a missing file, a
    // permissions error, or non-UTF-8 content.
    let contents = match std::fs::read_to_string(&marker) {
        Ok(c) => c,
        Err(_) => return false,
    };
    // Compare the first line only, trimming a trailing CR so a CRLF-written
    // marker still matches. `lines()` yields nothing for an empty string, so an
    // empty marker fails open as required.
    match contents.lines().next() {
        Some(first) => first.trim_end_matches('\r') == first_line,
        None => false,
    }
}

/// The library scan's bound on walked entries per root (contract section 17.1).
/// A guard on a pathological tree, not a measured capacity.
pub const LIBRARY_SCAN_MAX_ENTRIES: u64 = 10_000_000;

pub use fotella_core::CancelToken;

/// Why a walk ended (contract section 17.1 and 17.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanStop {
    /// The walk visited everything it was allowed to.
    Complete,
    /// A [`CancelToken`] was set. Wins over truncation at the same entry.
    Cancelled,
    /// `max_entries` was reached, whether or not another entry exists.
    Truncated,
}

/// The result of a streaming walk (contract section 17.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanEnd {
    /// Why the walk ended.
    pub stop: ScanStop,
    /// Entries walked: any type, depth 1 or deeper, past the exclusion filter.
    pub walked: u64,
    /// Photos handed to the callback.
    pub photos: u64,
    /// Directories not entered because they hold a root marker.
    pub nested_roots: Vec<PathBuf>,
    /// Descendants the walk could not read and skipped (contract section 17.1).
    /// A failure with no path of its own names the walk's start, because the
    /// directory it came from is unknown.
    pub unreadable: Vec<PathBuf>,
}

/// One step of a walk, for the library pass, which reports progress on trees
/// that hold no photos (contract section 17.5).
pub(crate) enum WalkEvent {
    /// An entry was counted; `walked` includes it.
    Entry { walked: u64 },
    /// The entry just counted is a photo.
    Photo(ScannedPhoto),
}

/// Options controlling an in-place scan.
#[derive(Debug, Clone)]
pub struct ScanOptions {
    /// Directory names (not paths) to skip entirely, matched case-insensitively
    /// against each directory's own file name.
    pub excluded_dir_names: Vec<String>,
    /// Whether to follow symlinks. Off by default so a scan cannot escape the
    /// tree it was pointed at, mirroring the containment lesson from the RE run
    /// where Wine's `Z: -> /` link let a scanner walk the whole host.
    pub follow_symlinks: bool,
    /// Whether to skip hidden entries (names beginning with `.`). Note that
    /// legacy sidecar is a file, not a directory, so this never hides sidecars
    /// from the sidecar reader; it only prunes dot-directories during scan.
    pub skip_hidden_dirs: bool,
    /// Checked before each walked entry (contract section 17.2). `None` by
    /// default.
    pub cancel: Option<CancelToken>,
    /// Bound on walked entries (contract section 17.1). `None` by default.
    pub max_entries: Option<u64>,
    /// The Options > File Types choices. A file whose proved extension has its
    /// checkbox off is not yielded, so a rescan drops its row (the file is not
    /// touched). All on by default; [`ScanOptions::library_default`] reads the
    /// running process's choices.
    pub file_types: fotella_core::FileTypes,
}

impl Default for ScanOptions {
    fn default() -> Self {
        ScanOptions {
            excluded_dir_names: vec![
                // the legacy app scratch and container directories (dossier section 5).
                "#db3".into(),
                "#db3_d".into(),
                "#cache".into(),
                "#tmp".into(),
                "#tmp_d".into(),
                // common VCS / OS noise
                ".git".into(),
                ".svn".into(),
            ],
            follow_symlinks: false,
            skip_hidden_dirs: false,
            cancel: None,
            max_entries: None,
            file_types: fotella_core::FileTypes::default(),
        }
    }
}

impl ScanOptions {
    /// The default options bounded by [`LIBRARY_SCAN_MAX_ENTRIES`], used by the
    /// library scan (contract section 17.1).
    pub fn library_default() -> Self {
        ScanOptions {
            max_entries: Some(LIBRARY_SCAN_MAX_ENTRIES),
            file_types: fotella_core::active_file_types(),
            ..ScanOptions::default()
        }
    }

    /// Add a directory name to the exclusion list.
    pub fn exclude(mut self, name: impl Into<String>) -> Self {
        self.excluded_dir_names.push(name.into());
        self
    }

    fn is_excluded_dir(&self, entry: &walkdir::DirEntry) -> bool {
        if !entry.file_type().is_dir() {
            return false;
        }
        self.is_excluded_dir_name(&entry.file_name().to_string_lossy())
    }

    /// Whether a directory of this name is pruned. The walk and the watcher's
    /// path rule (contract section 9) share this.
    pub(crate) fn is_excluded_dir_name(&self, name: &str) -> bool {
        if self.skip_hidden_dirs && name.starts_with('.') && name != "." && name != ".." {
            return true;
        }
        self.excluded_dir_names
            .iter()
            .any(|ex| ex.eq_ignore_ascii_case(name))
    }
}

/// One photo found by the scanner, with its in-place location and basic stat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannedPhoto {
    /// Absolute or root-relative path exactly as the walk produced it. The
    /// photo is left where it is; this is a reference, not a copy target.
    pub path: PathBuf,
    /// File size in bytes.
    pub size: u64,
    /// Last-modified time, used later as a cheap cache key with the path.
    pub modified: Option<SystemTime>,
    /// Lower-cased extension the content proves, as decided by [`admit`]. For
    /// a correctly named file this is its own extension; for an extensionless
    /// or mislabelled one it is the canonical extension of the detected kind
    /// (a `.dat` holding JPEG bytes carries `jpg` here). The on-disk name is
    /// in `path`. The media kind is derived from this field, see
    /// [`ScannedPhoto::media_kind`].
    pub extension: String,
}

impl ScannedPhoto {
    /// The media kind the proved `extension` maps to.
    pub fn media_kind(&self) -> Option<MediaKind> {
        fotella_image::media_kind_for_extension(&self.extension)
    }
}

/// Bytes read from a file head to sniff its content kind.
const SNIFF_HEAD_LEN: u64 = 256;

/// Extension of the thumbnail file a Canon card writes beside each RAW. It
/// holds JPEG bytes but is the camera's embedded preview, not a photograph, so
/// admitting it by magic would show a small thumbnail for every photograph and
/// double what the user sees.
const CANON_THUMBNAIL_EXTENSION: &str = "thm";

/// Extension families per detected kind; the first entry is the canonical
/// extension written when a file's own extension disagrees with its content.
/// This table is `fotella-image`'s natural future home.
fn family(kind: DetectedKind) -> &'static [&'static str] {
    match kind {
        DetectedKind::Jpeg => &["jpg", "jpeg", "jpe", "jfif"],
        DetectedKind::Png => &["png"],
        DetectedKind::Jxl => &["jxl"],
        DetectedKind::Tiff => &["tif", "tiff"],
        DetectedKind::WebP => &["webp"],
        DetectedKind::Avif => &["avif"],
        DetectedKind::Heif => &["heic", "heif"],
        DetectedKind::Gif => &["gif"],
        DetectedKind::Qoi => &["qoi"],
    }
}

/// What [`admit`] decided about one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Admission {
    /// The media kind of the proved extension.
    pub kind: MediaKind,
    /// What this build can do with the file, given its on-disk name.
    pub capability: DecodeCapability,
    /// The lower-cased extension the content proves.
    pub extension: String,
}

/// Lower-cased on-disk extension, empty when absent or not UTF-8.
pub(crate) fn disk_extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default()
}

/// Decide whether `path` is media, and what kind. Never returns an error.
///
/// Refused before any read: staging files (a staging file holding JPEG bytes
/// is an import in flight and must stay invisible), export output stages
/// (`.fotella-output-<job>-<seq>.part`, a half-written export) and Canon `.THM` previews.
/// A non-regular file (directory, FIFO) is refused without opening it, since
/// opening a FIFO from a watcher path would hang. Otherwise the extension and
/// a bounded head sniff are combined; see the table in the source.
pub fn admit(path: &Path) -> Option<Admission> {
    let name = path.file_name().map(|n| n.to_string_lossy());
    if name
        .as_deref()
        .is_some_and(|n| is_staging_name(n) || fotella_core::durable::is_output_staging_name(n))
    {
        return None;
    }
    let unwrapped = fotella_cloud::unwrap_icloud_placeholder_name(path);
    let ext = match unwrapped.as_deref() {
        Some(inner) => disk_extension(inner),
        None => disk_extension(path),
    };
    if ext == CANON_THUMBNAIL_EXTENSION {
        return None;
    }
    let is_cloud_placeholder = unwrapped.is_some()
        || matches!(
            fotella_cloud::classify_path_hydration(path, &[]),
            fotella_cloud::HydrationStatus::Placeholder(_)
        );
    if let Ok(meta) = std::fs::metadata(path) {
        if !meta.is_file() {
            return None;
        }
    }
    let proved = if fotella_image::VIDEO_EXTENSIONS.contains(&ext.as_str()) {
        ext.clone()
    } else if is_cloud_placeholder {
        // Never open an unhydrated cloud placeholder during scan (would trigger OS hydration).
        decide_extension(&ext, None)?
    } else {
        // Any open or read error counts as no sniff. Deliberate: an
        // unreadable notes.txt must not abort a whole scan, and an unreadable
        // .jpg stays admitted by name as it was before content sniffing.
        let sniffed = sniff_head(path);
        decide_extension(&ext, sniffed)?
    };
    let kind = fotella_image::media_kind_for_extension(&proved)?;
    let capability =
        decode_capability_for(&ext, &proved).unwrap_or(DecodeCapability::RecognisedUnsupported);
    Some(Admission {
        kind,
        capability,
        extension: proved,
    })
}

fn sniff_head(path: &Path) -> Option<DetectedKind> {
    let file = std::fs::File::open(path).ok()?;
    let mut head = Vec::with_capacity(SNIFF_HEAD_LEN as usize);
    file.take(SNIFF_HEAD_LEN).read_to_end(&mut head).ok()?;
    fotella_image::detect_kind(&head)
}

fn decide_extension(ext: &str, sniffed: Option<DetectedKind>) -> Option<String> {
    let known = fotella_image::is_photo_extension(ext);
    match sniffed {
        Some(k) if known && family(k).contains(&ext) => Some(ext.to_owned()),
        // TIFF-based RAW (.cr2, .nef, .dng) carries TIFF byte-order magic.
        Some(DetectedKind::Tiff) | None if fotella_image::RAW_EXTENSIONS.contains(&ext) => {
            Some(ext.to_owned())
        }
        None if known => Some(ext.to_owned()),
        Some(k) => Some(family(k)[0].to_owned()),
        None => None,
    }
}

/// The capability this build really has for a file named `.disk_ext` whose
/// content proves `proved_ext`. The decoder gates on the on-disk extension
/// before it sniffs, so the kind follows the proved extension but the
/// capability follows what `decode_file` will do.
pub(crate) fn decode_capability_for(disk_ext: &str, proved_ext: &str) -> Option<DecodeCapability> {
    use fotella_image::decode_capability_for_extension as cap;
    if disk_ext == proved_ext {
        return cap(proved_ext);
    }
    if cap(disk_ext) == Some(DecodeCapability::Contract)
        && cap(proved_ext) == Some(DecodeCapability::Contract)
    {
        return Some(DecodeCapability::Contract);
    }
    fotella_image::media_kind_for_extension(proved_ext)?;
    Some(DecodeCapability::RecognisedUnsupported)
}

/// Why a recognised file cannot be decoded in this build, or `None` when it
/// can (or is not media). Derived on read, never stored.
pub fn undecodable_reason(disk_ext: &str, proved_ext: &str) -> Option<String> {
    let disk = disk_ext.to_ascii_lowercase();
    match decode_capability_for(&disk, proved_ext)? {
        DecodeCapability::Contract | DecodeCapability::RawWorker => None,
        DecodeCapability::VideoUndecoded => {
            Some("video is recognised, but this build has no video decoder".to_owned())
        }
        DecodeCapability::RecognisedUnsupported if disk == proved_ext => Some(format!(
            "{} is recognised, but this build has no decoder for it",
            proved_ext.to_ascii_uppercase()
        )),
        DecodeCapability::RecognisedUnsupported => {
            let shown = if disk.is_empty() {
                "absent".to_owned()
            } else {
                format!(".{disk}")
            };
            Some(format!(
                "the content is {proved_ext} but the file extension is {shown}, and the decoder accepts files by extension"
            ))
        }
    }
}

/// The in-place scanner.
pub struct Scanner {
    options: ScanOptions,
}

impl Scanner {
    /// Create a scanner with the given options.
    pub fn new(options: ScanOptions) -> Self {
        Scanner { options }
    }

    /// Create a scanner with default options (the legacy app scratch dirs excluded).
    pub fn with_defaults() -> Self {
        Scanner::new(ScanOptions::default())
    }

    /// Scan `root` in place, returning every recognised photo. Directories on
    /// the exclusion list are pruned before descent, so their contents are
    /// never read. Fotella export directories are also pruned at any depth,
    /// identified by their marker file (see [`is_export_directory`]) rather than
    /// by name, so a user's own folder that merely shares the name
    /// `fotella-exports` is still scanned. This call returns only photos, so it
    /// has no way to report a skipped entry: a walk that read past an unreadable
    /// descendant is an error here, naming the first one, so a permissions
    /// problem is a finding, not a gap. [`Scanner::scan_each`] reports them in
    /// [`ScanEnd::unreadable`] instead.
    ///
    /// A cancelled or truncated walk returns [`CatalogError::ScanStopped`] and
    /// never a partial list (contract section 10).
    pub fn scan(&self, root: impl AsRef<Path>) -> Result<Vec<ScannedPhoto>> {
        let mut out = Vec::new();
        let end = self.scan_each(root, |photo| {
            out.push(photo);
            Ok(())
        })?;
        match end.stop {
            ScanStop::Complete => match end.unreadable.first() {
                None => Ok(out),
                Some(first) => Err(CatalogError::io(
                    first,
                    std::io::Error::other(format!(
                        "the walk could not read {} entries",
                        end.unreadable.len()
                    )),
                )),
            },
            stop => Err(CatalogError::ScanStopped {
                stop,
                walked: end.walked,
            }),
        }
    }

    /// Walk `root`, handing each photo to `on_photo` with no accumulation
    /// (contract section 17.1 and 17.2). The same pruning as [`Scanner::scan`]
    /// applies, and a directory below `root` holding a file named
    /// [`ROOT_MARKER_NAME`] is not entered and is named in
    /// [`ScanEnd::nested_roots`]. An error from `on_photo` ends the walk with
    /// that error, and so does a failure to read `root` itself. A descendant that
    /// cannot be read is skipped and named in [`ScanEnd::unreadable`].
    pub fn scan_each<F>(&self, root: impl AsRef<Path>, mut on_photo: F) -> Result<ScanEnd>
    where
        F: FnMut(ScannedPhoto) -> Result<()>,
    {
        self.walk(root.as_ref(), |event| match event {
            WalkEvent::Entry { .. } => Ok(()),
            WalkEvent::Photo(photo) => on_photo(photo),
        })
    }

    /// The walk behind [`Scanner::scan_each`], which also reports each counted
    /// entry.
    pub(crate) fn walk<F>(&self, root: &Path, mut on_event: F) -> Result<ScanEnd>
    where
        F: FnMut(WalkEvent) -> Result<()>,
    {
        let cancelled = || {
            self.options
                .cancel
                .as_ref()
                .is_some_and(CancelToken::is_cancelled)
        };
        let mut end = ScanEnd {
            stop: ScanStop::Complete,
            walked: 0,
            photos: 0,
            nested_roots: Vec::new(),
            unreadable: Vec::new(),
        };
        if cancelled() {
            end.stop = ScanStop::Cancelled;
            return Ok(end);
        }
        if self.options.max_entries == Some(0) {
            end.stop = ScanStop::Truncated;
            return Ok(end);
        }

        let mut walker = WalkDir::new(root)
            .follow_links(self.options.follow_symlinks)
            .into_iter()
            .filter_entry(|e| {
                // Prune excluded names and marked export directories before
                // descent. `is_export_directory` only inspects directories, so
                // guard the (slightly more expensive) marker read behind a
                // directory check to avoid a stat-and-read per file.
                if self.options.is_excluded_dir(e) {
                    return false;
                }
                if e.file_type().is_dir() && is_export_directory(e.path()) {
                    return false;
                }
                true
            });

        loop {
            if cancelled() {
                end.stop = ScanStop::Cancelled;
                return Ok(end);
            }
            let Some(entry) = walker.next() else {
                return Ok(end);
            };
            let entry = match entry {
                Ok(entry) => Some(entry),
                Err(e) if e.depth() == 0 => return Err(walk_error(e, root)),
                Err(e) => {
                    // Counted, so a tree of unreadable entries still obeys the
                    // bound. A failed directory's own entry was counted when it
                    // was yielded, so such a directory counts twice (17.1).
                    end.walked += 1;
                    on_event(WalkEvent::Entry { walked: end.walked })?;
                    end.unreadable.push(e.path().unwrap_or(root).to_path_buf());
                    None
                }
            };

            // The start of the walk is not a walked entry (contract 17.1). A
            // file given as the start is still scanned, as it always was. A
            // failure that reached this point is always a counted one.
            let mut counted = true;
            if let Some(entry) = entry {
                counted = entry.depth() > 0;
                if !counted && entry.file_type().is_dir() {
                    continue;
                }
                if counted && entry.file_type().is_dir() && holds_root_marker(entry.path()) {
                    end.nested_roots.push(entry.path().to_path_buf());
                    walker.skip_current_dir();
                    continue;
                }

                if counted {
                    end.walked += 1;
                    on_event(WalkEvent::Entry { walked: end.walked })?;
                }
                if entry.file_type().is_file() {
                    let path = entry.path();
                    if let Some(admission) = admit(path).filter(|a| {
                        fotella_image::extension_allowed(&self.options.file_types, &a.extension)
                    }) {
                        match entry.metadata() {
                            Ok(meta) => {
                                end.photos += 1;
                                on_event(WalkEvent::Photo(ScannedPhoto {
                                    path: path.to_path_buf(),
                                    size: meta.len(),
                                    modified: meta.modified().ok(),
                                    extension: admission.extension,
                                }))?;
                            }
                            Err(_) if counted => end.unreadable.push(path.to_path_buf()),
                            Err(e) => return Err(walk_error(e, root)),
                        }
                    }
                }
            }

            // Cancel wins over truncation at the same entry (contract 17.2).
            if cancelled() {
                end.stop = ScanStop::Cancelled;
                return Ok(end);
            }
            if counted && self.options.max_entries == Some(end.walked) {
                end.stop = ScanStop::Truncated;
                return Ok(end);
            }
        }
    }
}

/// A walk failure as a catalog error, at its own path or else at the walk's start.
fn walk_error(e: walkdir::Error, root: &Path) -> CatalogError {
    let path = e.path().unwrap_or(root).to_path_buf();
    match e.into_io_error() {
        Some(io) => CatalogError::io(path, io),
        None => CatalogError::io(path, std::io::Error::other("walk error")),
    }
}

/// True when `dir` holds a root marker. Presence alone decides it, whatever the
/// contents (contract section 17.1); a directory of that name is not a marker.
pub(crate) fn holds_root_marker(dir: &Path) -> bool {
    std::fs::symlink_metadata(dir.join(ROOT_MARKER_NAME)).is_ok_and(|m| !m.is_dir())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// `walk` is the only way to set a token during an entry, because the public
    /// calls only hand over photos.
    #[test]
    fn a_cancel_during_an_unreadable_entry_wins_over_the_bound_at_that_entry() {
        let base = std::env::temp_dir().join(format!("fotella-walk-{}", std::process::id()));
        let locked = base.join("locked");
        std::fs::create_dir_all(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let binds = std::fs::read_dir(&locked).is_err();

        let token = CancelToken::new();
        let inner = token.clone();
        // Two counts for the one directory: its entry, then its read failure.
        let end = Scanner::new(ScanOptions {
            cancel: Some(token),
            max_entries: Some(2),
            ..ScanOptions::default()
        })
        .walk(&base, |event| {
            if matches!(event, WalkEvent::Entry { walked: 2 }) {
                inner.cancel();
            }
            Ok(())
        });

        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::remove_dir_all(&base).unwrap();
        // Root can list a mode-000 directory, so nothing is proved there.
        if binds {
            let end = end.unwrap();
            assert_eq!(end.stop, ScanStop::Cancelled);
            assert_eq!(end.walked, 2);
            assert_eq!(end.unreadable, vec![locked]);
        }
    }
}
