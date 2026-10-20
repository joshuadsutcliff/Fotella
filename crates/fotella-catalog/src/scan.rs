//! In-place folder scanner with an exclusion list.
//!
//! The ratified design (section 1) requires that fotella "indexes folders in
//! place": it records where photos already live and never moves or copies them.
//! Picasa itself has a folder exclusion list and scan modes (dossier section
//! 6); this is the Rust equivalent.
//!
//! The scanner walks a root directory, yields every recognised photo with its
//! size and mtime, and skips any directory whose name is on the exclusion list.
//! Picasa's own working directories (`#db3`, `#cache`, `#tmp`) and the
//! `.picasaoriginals` backup folder are excluded by default so a migrated
//! library does not index Picasa's scratch space as if it were photos.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use walkdir::WalkDir;

use crate::error::{CatalogError, Result};
use crate::PHOTO_EXTENSIONS;

/// Name of the marker file that identifies a fotella export directory.
///
/// Mirrors `fotella_export::EXPORT_MARKER_NAME`. It is duplicated here rather
/// than taken as a dependency on `fotella-export`: the catalog scanner is a
/// foundation crate and `fotella-export` sits above it, so depending upward
/// would invert the layering (and risk a cycle). The round-6 contract fixes
/// both the name and the marker's first line, so the constant is stable.
const EXPORT_MARKER_NAME: &str = ".fotella-exports";

/// Marker name written by this product before it was renamed from Grainfold.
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
    /// `.picasa.ini` is a file, not a directory, so this never hides sidecars
    /// from the sidecar reader; it only prunes dot-directories during scan.
    pub skip_hidden_dirs: bool,
}

impl Default for ScanOptions {
    fn default() -> Self {
        ScanOptions {
            excluded_dir_names: vec![
                // Picasa scratch and container directories (dossier section 5).
                "#db3".into(),
                "#db3_d".into(),
                "#cache".into(),
                "#tmp".into(),
                "#tmp_d".into(),
                // Picasa's non-destructive original backups: not library photos.
                ".picasaoriginals".into(),
                // common VCS / OS noise
                ".git".into(),
                ".svn".into(),
            ],
            follow_symlinks: false,
            skip_hidden_dirs: false,
        }
    }
}

impl ScanOptions {
    /// Add a directory name to the exclusion list.
    pub fn exclude(mut self, name: impl Into<String>) -> Self {
        self.excluded_dir_names.push(name.into());
        self
    }

    fn is_excluded_dir(&self, entry: &walkdir::DirEntry) -> bool {
        if !entry.file_type().is_dir() {
            return false;
        }
        let name = entry.file_name().to_string_lossy();
        if self.skip_hidden_dirs && name.starts_with('.') && name != "." && name != ".." {
            return true;
        }
        self.excluded_dir_names
            .iter()
            .any(|ex| ex.eq_ignore_ascii_case(&name))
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
    /// Lower-cased extension that caused this file to be recognised as a photo.
    pub extension: String,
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

    /// Create a scanner with default options (Picasa scratch dirs excluded).
    pub fn with_defaults() -> Self {
        Scanner::new(ScanOptions::default())
    }

    /// Scan `root` in place, returning every recognised photo. Directories on
    /// the exclusion list are pruned before descent, so their contents are
    /// never read. Fotella export directories are also pruned at any depth,
    /// identified by their marker file (see [`is_export_directory`]) rather than
    /// by name, so a user's own folder that merely shares the name
    /// `fotella-exports` is still scanned. Unreadable entries surface as an
    /// error rather than being silently skipped, so a permissions problem is a
    /// finding, not a gap.
    pub fn scan(&self, root: impl AsRef<Path>) -> Result<Vec<ScannedPhoto>> {
        let root = root.as_ref();
        let mut out = Vec::new();

        let walker = WalkDir::new(root)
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

        for entry in walker {
            let entry = entry.map_err(|e| {
                let path = e
                    .path()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| root.to_path_buf());
                match e.into_io_error() {
                    Some(io) => CatalogError::io(path, io),
                    None => CatalogError::io(path, std::io::Error::other("walk error")),
                }
            })?;

            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();
            let ext = match path.extension().and_then(|e| e.to_str()) {
                Some(e) => e.to_ascii_lowercase(),
                None => continue,
            };
            if !PHOTO_EXTENSIONS.contains(&ext.as_str()) {
                continue;
            }

            let meta = entry.metadata().map_err(|e| match e.into_io_error() {
                Some(io) => CatalogError::io(path, io),
                None => CatalogError::io(path, std::io::Error::other("metadata error")),
            })?;

            out.push(ScannedPhoto {
                path: path.to_path_buf(),
                size: meta.len(),
                modified: meta.modified().ok(),
                extension: ext,
            });
        }

        Ok(out)
    }
}
