//! In-place folder scanner with an exclusion list.
//!
//! The ratified design (section 1) requires that grainfold "indexes folders in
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
    /// never read. Unreadable entries surface as an error rather than being
    /// silently skipped, so a permissions problem is a finding, not a gap.
    pub fn scan(&self, root: impl AsRef<Path>) -> Result<Vec<ScannedPhoto>> {
        let root = root.as_ref();
        let mut out = Vec::new();

        let walker = WalkDir::new(root)
            .follow_links(self.options.follow_symlinks)
            .into_iter()
            .filter_entry(|e| !self.options.is_excluded_dir(e));

        for entry in walker {
            let entry = entry.map_err(|e| {
                let path = e.path().map(Path::to_path_buf).unwrap_or_else(|| root.to_path_buf());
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

            let meta = entry
                .metadata()
                .map_err(|e| match e.into_io_error() {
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
