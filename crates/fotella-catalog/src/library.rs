//! Library roots: identity, the persisted set and the library scan (Phase 3
//! contract sections 8 and 17).
//!
//! A library root is recognised by a marker file, never by its mount path,
//! because mount paths change across a remount. The set of roots lives in a
//! small file beside the catalog database rather than in it, because the index
//! is rebuildable and the set of folders a user chose is not (contract section
//! 17.6). [`Library`] owns that file, decides what an added path is (17.7),
//! reports what each root's disk says (17.8) and runs the scan pass (17.3, 17.4)
//! on the caller's thread or on its own (17.5).

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{SystemTime, UNIX_EPOCH};

use fotella_core::durable;

use crate::error::CatalogError;
use crate::import::{decode_path, encode_path};
use crate::index::{file_absent, is_under, CatalogIndex};
use crate::scan::{CancelToken, ScanEnd, ScanOptions, ScanStop, ScannedPhoto, Scanner, WalkEvent};

/// File name of the root marker placed at a library root (contract section 8).
pub const ROOT_MARKER_NAME: &str = ".fotella-root";

/// First line of the root marker contents, version 1 (contract section 8).
pub const ROOT_MARKER_HEADER: &str = "fotella-root v1";

/// Prefix of every root token (contract section 8).
pub const ROOT_TOKEN_PREFIX: &str = "fr-";

/// File name of the persisted set of roots, beside the catalog database
/// (contract section 17.6).
pub const LIBRARY_FILE_NAME: &str = "fotella-library.roots";

/// Photos in one committed batch of a pass (contract section 17.3).
pub const SCAN_BATCH_PHOTOS: usize = 256;

/// Walked entries or reconciled rows between progress reports (contract section
/// 17.5).
pub const SCAN_PROGRESS_ENTRIES: u64 = 1024;

/// The file format version this build writes and reads (contract section 17.6).
const LIBRARY_VERSION: u32 = 1;

/// Header of the persisted set, up to the version number.
const LIBRARY_HEADER_PREFIX: &str = "fotella-library v";

/// Longest marker read. A valid marker is far shorter, so a marker of this size
/// fails to parse without the whole file being read.
const MARKER_READ_LIMIT: u64 = 256;

/// A validated library root token: `fr-` then 16 lowercase hex characters
/// (contract section 8). The token is opaque; equality of tokens is the only
/// meaning it carries.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RootId(String);

impl RootId {
    /// Parse a token, accepting only `fr-` followed by exactly 16 lowercase
    /// hex characters (contract section 8). Anything else returns `None`.
    pub fn parse(token: &str) -> Option<RootId> {
        let hex = token.strip_prefix(ROOT_TOKEN_PREFIX)?;
        if hex.len() == 16 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            Some(RootId(token.to_string()))
        } else {
            None
        }
    }

    /// The token text (contract section 8).
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The exact marker file contents for this root:
    /// `fotella-root v1\n<token>\n` (contract section 8).
    pub fn marker_contents(&self) -> String {
        format!("{ROOT_MARKER_HEADER}\n{}\n", self.0)
    }

    /// Parse marker file contents strictly (contract section 8). The contents
    /// must be exactly the header line, the token line and a final newline,
    /// with no carriage returns, extra lines or surrounding space.
    pub fn from_marker_contents(contents: &str) -> Option<RootId> {
        let rest = contents.strip_prefix(ROOT_MARKER_HEADER)?;
        let rest = rest.strip_prefix('\n')?;
        let token = rest.strip_suffix('\n')?;
        RootId::parse(token)
    }

    /// A new token with no random number generator: a hash of the time, the
    /// process, a counter, a stack address and the path, the same approach as
    /// [`crate::journal::new_shoot_id`] (contract section 8).
    fn generate(path: &Path) -> RootId {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos: i128 = match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(d) => d.as_nanos() as i128,
            Err(e) => -(e.duration().as_nanos() as i128),
        };
        let local = 0u8;
        let addr = std::ptr::addr_of!(local) as usize as u64;
        let mut h = blake3::Hasher::new();
        h.update(&nanos.to_le_bytes());
        h.update(&std::process::id().to_le_bytes());
        h.update(&COUNTER.fetch_add(1, Ordering::Relaxed).to_le_bytes());
        h.update(&addr.to_le_bytes());
        h.update(&encode_path(path));
        RootId(format!(
            "{ROOT_TOKEN_PREFIX}{}",
            to_hex(&h.finalize().as_bytes()[..8])
        ))
    }
}

impl std::fmt::Display for RootId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// One persisted row: a token and the canonical path it was last seen at
/// (contract section 17.6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryRoot {
    /// The root's token.
    pub id: RootId,
    /// The root's path, stored canonical.
    pub path: PathBuf,
}

/// What the disk says about a root right now (contract section 17.8). No status
/// removes a row, and only [`RootStatus::Available`] is scanned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RootStatus {
    /// The path is a directory whose marker holds this token.
    Available,
    /// The path is missing or not a directory.
    Absent,
    /// A directory with no marker.
    MarkerMissing,
    /// The marker exists but cannot be read or does not parse.
    MarkerUnreadable,
    /// Another root's marker: a different disk at this mount point.
    TokenMismatch {
        /// The token the marker holds.
        found: RootId,
    },
    /// Two rows share this token. Unavailable until
    /// [`Library::pick_root`] keeps one.
    Cloned {
        /// Every path carrying the token, in row order.
        paths: Vec<PathBuf>,
    },
}

/// What [`Library::add_root`] decided (contract section 17.7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddOutcome {
    /// A new row, with a new token or the token the marker already held.
    Added(LibraryRoot),
    /// This directory already has a row; nothing was written.
    AlreadyPresent(LibraryRoot),
    /// The marker's root moved here: its rows were rebased.
    Relocated {
        /// The row at its new path.
        root: LibraryRoot,
        /// The path it moved from.
        from: PathBuf,
    },
    /// Another path still bears this token: both rows are kept.
    Cloned {
        /// The new row.
        root: LibraryRoot,
        /// The path that still bears the token.
        other: PathBuf,
    },
}

/// Errors from the library file, its roots and its scans (contract section 17).
#[derive(Debug, thiserror::Error)]
pub enum LibraryError {
    /// The path is not a directory or cannot be canonicalized.
    #[error("not a directory, or the path cannot be resolved")]
    NotADirectory,

    /// One owner per photo: a root inside a root is refused in either direction.
    #[error("{inner} is nested with the library root {outer}")]
    NestedRoot {
        /// The path inside.
        inner: PathBuf,
        /// The path containing it.
        outer: PathBuf,
    },

    /// A marker exists and does not parse. It is never overwritten.
    #[error("the root marker exists but does not parse")]
    MarkerMalformed,

    /// No row has that token, or that token has no row at that path.
    #[error("no such library root")]
    RootNotFound,

    /// A scan from this [`Library`] is running. Cancel and join first.
    #[error("a scan is running on this root")]
    ScanActive,

    /// The file was written by a newer Fotella and was left untouched.
    #[error("library file version {found} is newer than supported version {supported}")]
    VersionTooNew {
        /// The version in the file.
        found: u32,
        /// The newest version this build reads.
        supported: u32,
    },

    /// The file is damaged. It is never read as an empty library.
    #[error("library file is damaged: {reason}")]
    Corrupt {
        /// What was wrong.
        reason: String,
    },

    /// An I/O error, carrying the path it happened on. A panic on a scan thread
    /// also surfaces as this, from [`ScanHandle::join`].
    #[error("io error at {path}: {source}")]
    Io {
        /// Path the error was observed on.
        path: PathBuf,
        /// Underlying error.
        source: std::io::Error,
    },

    /// An error from the index.
    #[error(transparent)]
    Catalog(#[from] CatalogError),
}

/// Which stage of a pass a report comes from (contract section 17.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanPhase {
    /// Walking the tree and committing batches.
    Walking,
    /// The end of a complete pass: relink and prune.
    Reconciling,
}

/// One progress report (contract section 17.5). A row counted as committed is
/// visible to any other connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanProgress {
    /// The root being scanned.
    pub root: RootId,
    /// The stage.
    pub phase: ScanPhase,
    /// Entries walked in this root so far.
    pub walked: u64,
    /// Photos found in this root so far.
    pub photos: u64,
    /// Photos of this root committed so far.
    pub committed: u64,
}

/// How one root's pass ended (contract sections 17.3 and 17.8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RootScanResult {
    /// The root was not `Available`; nothing under it was touched.
    Unavailable(RootStatus),
    /// The walk ended. `relinked` and `pruned` are empty unless it ended
    /// [`ScanStop::Complete`].
    Scanned {
        /// How the walk ended.
        end: ScanEnd,
        /// Rows relinked.
        relinked: usize,
        /// Paths pruned.
        pruned: Vec<String>,
    },
    /// The pass itself failed, with the error's text: the root could not be read
    /// after passing its status check, its marker was lost or replaced mid-pass,
    /// or a SQLite transaction failed. An unreadable descendant is not this; it
    /// is named in [`ScanEnd::unreadable`]. Later roots still ran.
    Failed(String),
    /// A cancel in an earlier root stopped the pass before this one.
    NotStarted,
}

/// One root's line in a [`LibraryScanReport`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootScanReport {
    /// The root's token.
    pub id: RootId,
    /// The root's path.
    pub path: PathBuf,
    /// How its pass ended.
    pub result: RootScanResult,
}

/// The result of a library scan, one line per row in row order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryScanReport {
    /// One report per root.
    pub roots: Vec<RootScanReport>,
}

/// Tokens with a scan running, shared with spawned scans (contract section 17.7).
type ActiveSet = Arc<Mutex<HashSet<RootId>>>;

/// Holds tokens in the active set; clears them on drop, even in a panic.
struct ActiveGuard {
    set: ActiveSet,
    ids: Vec<RootId>,
    released: Arc<std::sync::atomic::AtomicBool>,
}

impl ActiveGuard {
    fn acquire(
        set: &ActiveSet,
        rows: &[LibraryRoot],
    ) -> Result<(ActiveGuard, Arc<std::sync::atomic::AtomicBool>), LibraryError> {
        let mut held = set.lock().unwrap_or_else(|e| e.into_inner());
        if rows.iter().any(|r| held.contains(&r.id)) {
            return Err(LibraryError::ScanActive);
        }
        let ids: Vec<RootId> = rows.iter().map(|r| r.id.clone()).collect();
        held.extend(ids.iter().cloned());
        let released = Arc::new(std::sync::atomic::AtomicBool::new(false));
        Ok((
            ActiveGuard {
                set: Arc::clone(set),
                ids,
                released: Arc::clone(&released),
            },
            released,
        ))
    }
}

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        if !self.released.swap(true, Ordering::SeqCst) {
            let mut held = self.set.lock().unwrap_or_else(|e| e.into_inner());
            for id in &self.ids {
                held.remove(id);
            }
        }
    }
}

/// The persisted set of library roots (contract section 17.6).
#[derive(Debug)]
pub struct Library {
    file: PathBuf,
    rows: Vec<LibraryRoot>,
    active: ActiveSet,
}

impl Library {
    /// Read the set at `path`. An absent file is an empty library and nothing
    /// is written. A newer version or a damaged file is refused, never read as
    /// empty (contract section 17.6).
    pub fn open(path: impl AsRef<Path>) -> Result<Library, LibraryError> {
        let file = path.as_ref().to_path_buf();
        let rows = match fs::read(&file) {
            Ok(bytes) => parse_library(&bytes)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(source) => return Err(LibraryError::Io { path: file, source }),
        };
        Ok(Library {
            file,
            rows,
            active: ActiveSet::default(),
        })
    }

    /// [`Library::open`] on [`LIBRARY_FILE_NAME`] in the database's directory.
    pub fn beside(db_path: impl AsRef<Path>) -> Result<Library, LibraryError> {
        let dir = db_path.as_ref().parent().unwrap_or(Path::new(""));
        Library::open(dir.join(LIBRARY_FILE_NAME))
    }

    /// The rows, in add order (contract section 17.6).
    pub fn roots(&self) -> &[LibraryRoot] {
        &self.rows
    }

    /// The root's status, computed from the disk on each call (contract section
    /// 17.8).
    pub fn status(&self, root: &LibraryRoot) -> RootStatus {
        status_of(&self.rows, root)
    }

    /// Add `path`, taking the first matching row of contract section 17.7.
    pub fn add_root(
        &mut self,
        path: impl AsRef<Path>,
        index: &mut CatalogIndex,
    ) -> Result<AddOutcome, LibraryError> {
        let path = fs::canonicalize(path.as_ref()).map_err(|_| LibraryError::NotADirectory)?;
        if !path.is_dir() {
            return Err(LibraryError::NotADirectory);
        }
        if let Some(row) = self.rows.iter().find(|r| same_directory(&r.path, &path)) {
            return Ok(AddOutcome::AlreadyPresent(row.clone()));
        }
        for row in &self.rows {
            let stored = fs::canonicalize(&row.path).unwrap_or_else(|_| row.path.clone());
            if path.starts_with(&row.path) || path.starts_with(&stored) {
                return Err(LibraryError::NestedRoot {
                    inner: path,
                    outer: row.path.clone(),
                });
            }
            if row.path.starts_with(&path) || stored.starts_with(&path) {
                return Err(LibraryError::NestedRoot {
                    inner: row.path.clone(),
                    outer: path,
                });
            }
        }

        let marker = path.join(ROOT_MARKER_NAME);
        let token = if fs::symlink_metadata(&marker).is_ok() {
            Some(read_marker(&path).ok_or(LibraryError::MarkerMalformed)?)
        } else {
            None
        };

        if let Some(token) = &token {
            let same_token: Vec<usize> = (0..self.rows.len())
                .filter(|&i| &self.rows[i].id == token)
                .collect();
            if let Some(&first) = same_token.first() {
                let bearer = same_token
                    .iter()
                    .map(|&i| &self.rows[i])
                    .find(|r| read_marker(&r.path).as_ref() == Some(token));
                let root = LibraryRoot {
                    id: token.clone(),
                    path: path.clone(),
                };
                if let Some(bearer) = bearer {
                    let other = bearer.path.clone();
                    let mut rows = self.rows.clone();
                    rows.push(root.clone());
                    self.persist(rows)?;
                    return Ok(AddOutcome::Cloned { root, other });
                }
                self.refuse_if_active(token)?;
                let from = self.rows[first].path.clone();
                // Rows first and the file second, so a crash between them leaves
                // the root Absent and a repeat of this add finishes (17.7).
                index.rebase_root(&from, &path)?;
                let mut rows = self.rows.clone();
                rows[first] = root.clone();
                self.persist(rows)?;
                return Ok(AddOutcome::Relocated { root, from });
            }
        }

        let id = match token {
            Some(token) => token,
            None => {
                let id = RootId::generate(&path);
                write_marker(&path, &id)?;
                id
            }
        };
        let root = LibraryRoot { id, path };
        let mut rows = self.rows.clone();
        rows.push(root.clone());
        self.persist(rows)?;
        Ok(AddOutcome::Added(root))
    }

    /// Forget a root: delete its rows from the index, then rewrite the file, and
    /// return the paths deleted (contract section 17.7). Touches no photo, no
    /// sidecar and no marker, and works on an offline root. A token with two rows
    /// (a clone) loses both.
    pub fn remove_root(
        &mut self,
        id: &RootId,
        index: &mut CatalogIndex,
    ) -> Result<Vec<String>, LibraryError> {
        self.refuse_if_active(id)?;
        if !self.rows.iter().any(|r| &r.id == id) {
            return Err(LibraryError::RootNotFound);
        }
        let mut deleted = Vec::new();
        for row in self.rows.iter().filter(|r| &r.id == id) {
            deleted.extend(index.delete_under_root(&row.path)?);
        }
        let rows = self.rows.iter().filter(|r| &r.id != id).cloned().collect();
        self.persist(rows)?;
        Ok(deleted)
    }

    /// Resolve a clone: keep the row of `id` at `keep_path` and drop that token's
    /// other rows (contract section 17.8). An unknown token or path is
    /// [`LibraryError::RootNotFound`].
    ///
    /// Each dropped row's photo rows move under the kept path, keeping their ids.
    /// A photo row that would land on a path already indexed is deleted and the
    /// row at that path stands; the others still move. Rows first and the file
    /// second, so a crash between them leaves two file rows and a repeat of the
    /// pick finishes.
    pub fn pick_root(
        &mut self,
        id: &RootId,
        keep_path: impl AsRef<Path>,
        index: &mut CatalogIndex,
    ) -> Result<LibraryRoot, LibraryError> {
        self.refuse_if_active(id)?;
        let keep_path = keep_path.as_ref();
        let keep = fs::canonicalize(keep_path).unwrap_or_else(|_| keep_path.to_path_buf());
        let kept = self
            .rows
            .iter()
            .find(|r| &r.id == id && (r.path == keep_path || r.path == keep))
            .cloned()
            .ok_or(LibraryError::RootNotFound)?;
        for dropped in self
            .rows
            .iter()
            .filter(|r| &r.id == id && r.path != kept.path)
        {
            index.rebase_or_delete_root(&dropped.path, &kept.path)?;
        }
        let rows = self
            .rows
            .iter()
            .filter(|r| &r.id != id || r.path == kept.path)
            .cloned()
            .collect();
        self.persist(rows)?;
        Ok(kept)
    }

    /// Run a pass on this thread, per root in row order (contract sections 17.3
    /// and 17.4). An error in one root is that root's `Failed`; a cancel makes
    /// later roots `NotStarted`.
    pub fn scan_blocking<F>(
        &self,
        index: &mut CatalogIndex,
        options: ScanOptions,
        mut progress: F,
    ) -> Result<LibraryScanReport, LibraryError>
    where
        F: FnMut(ScanProgress),
    {
        let (_guard, _) = ActiveGuard::acquire(&self.active, &self.rows)?;
        run_pass(&self.rows, index, &options, &mut progress)
    }

    /// Run a pass over one root on this thread, the bounded rescan the watcher's
    /// `Overflow` and `RootFound` call for (contract section 9). Every rule of
    /// the pass holds: a root that is not `Available` is reported and nothing
    /// under it is pruned. An unknown token is [`LibraryError::RootNotFound`].
    pub fn rescan_root<F>(
        &self,
        id: &RootId,
        index: &mut CatalogIndex,
        options: ScanOptions,
        mut progress: F,
    ) -> Result<LibraryScanReport, LibraryError>
    where
        F: FnMut(ScanProgress),
    {
        let rows = self.rows_of(id)?;
        let (_guard, _) = ActiveGuard::acquire(&self.active, &rows)?;
        run_pass(&rows, index, &options, &mut progress)
    }

    /// [`Library::rescan_root`] on its own thread with its own [`CatalogIndex`]
    /// at `db_path`. If a scan from this `Library` holds the root,
    /// [`ScanHandle::join`] returns [`LibraryError::ScanActive`].
    pub fn spawn_rescan_root(
        &self,
        id: &RootId,
        db_path: impl AsRef<Path>,
        options: ScanOptions,
    ) -> Result<ScanHandle, LibraryError> {
        let rows = self.rows_of(id)?;
        Ok(self.spawn_rows(rows, db_path, options, Box::new(|_| {})))
    }

    /// The rows of one token. A clone has two, so its status stays `Cloned`.
    fn rows_of(&self, id: &RootId) -> Result<Vec<LibraryRoot>, LibraryError> {
        let rows: Vec<LibraryRoot> = self.rows.iter().filter(|r| &r.id == id).cloned().collect();
        if rows.is_empty() {
            return Err(LibraryError::RootNotFound);
        }
        Ok(rows)
    }

    /// Run a pass on its own thread with its own [`CatalogIndex`] at `db_path`,
    /// from a snapshot of the roots (contract section 17.5). If a scan from this
    /// `Library` is already running, [`ScanHandle::join`] returns
    /// [`LibraryError::ScanActive`].
    pub fn spawn_scan(&self, db_path: impl AsRef<Path>, options: ScanOptions) -> ScanHandle {
        self.spawn_scan_with_hook(db_path, options, Box::new(|_| {}))
    }

    /// [`Library::spawn_scan`] with a hook called on the worker after each report
    /// is sent. Test seam only.
    #[doc(hidden)]
    pub fn spawn_scan_with_hook(
        &self,
        db_path: impl AsRef<Path>,
        options: ScanOptions,
        hook: Box<dyn FnMut(&ScanProgress) + Send>,
    ) -> ScanHandle {
        self.spawn_rows(self.rows.clone(), db_path, options, hook)
    }

    fn spawn_rows(
        &self,
        rows: Vec<LibraryRoot>,
        db_path: impl AsRef<Path>,
        mut options: ScanOptions,
        mut hook: Box<dyn FnMut(&ScanProgress) + Send>,
    ) -> ScanHandle {
        let cancel = options.cancel.get_or_insert_with(CancelToken::new).clone();
        let db_path = db_path.as_ref().to_path_buf();
        let panic_path = db_path.clone();
        // Taken here, not on the thread, so a remove straight after the spawn is
        // refused rather than racing the thread's start.
        let active_set = Arc::clone(&self.active);
        let active_ids: Vec<RootId> = rows.iter().map(|r| r.id.clone()).collect();
        let acquired = ActiveGuard::acquire(&self.active, &rows);
        let released = acquired.as_ref().ok().map(|(_, r)| Arc::clone(r));
        let (tx, rx) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            let (_guard, _) = acquired?;
            let mut index = CatalogIndex::open(&db_path)?;
            run_pass(&rows, &mut index, &options, &mut |report: ScanProgress| {
                let _ = tx.send(report.clone());
                hook(&report);
            })
        });
        ScanHandle {
            rx,
            cancel,
            thread,
            db_path: panic_path,
            active_set,
            active_ids,
            released,
        }
    }

    fn refuse_if_active(&self, id: &RootId) -> Result<(), LibraryError> {
        let held = self.active.lock().unwrap_or_else(|e| e.into_inner());
        if held.contains(id) {
            Err(LibraryError::ScanActive)
        } else {
            Ok(())
        }
    }

    /// Write `rows` durably, then adopt them, so a failed write changes nothing.
    fn persist(&mut self, rows: Vec<LibraryRoot>) -> Result<(), LibraryError> {
        write_library(&self.file, &rows)?;
        self.rows = rows;
        Ok(())
    }
}

/// A running scan (contract section 17.5).
#[derive(Debug)]
pub struct ScanHandle {
    rx: Receiver<ScanProgress>,
    cancel: CancelToken,
    thread: JoinHandle<Result<LibraryScanReport, LibraryError>>,
    db_path: PathBuf,
    active_set: ActiveSet,
    active_ids: Vec<RootId>,
    released: Option<Arc<std::sync::atomic::AtomicBool>>,
}

impl ScanHandle {
    /// The next undelivered report. Never blocks.
    pub fn try_progress(&self) -> Option<ScanProgress> {
        self.rx.try_recv().ok()
    }

    /// Set the token and return at once.
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// Signal cancellation and release the active-scan guard immediately so the
    /// UI thread never blocks on `thread.join()` when quiescing or shutting
    /// down a running scan.
    pub fn abandon(self) {
        self.cancel.cancel();
        if let Some(released) = &self.released {
            if !released.swap(true, Ordering::SeqCst) {
                let mut held = self.active_set.lock().unwrap_or_else(|e| e.into_inner());
                for id in &self.active_ids {
                    held.remove(id);
                }
            }
        }
    }

    /// Whether the thread has ended. Never blocks.
    pub fn is_finished(&self) -> bool {
        self.thread.is_finished()
    }

    /// Block until the thread ends. A panic on the thread is returned as
    /// [`LibraryError::Io`], not raised again here.
    pub fn join(self) -> Result<LibraryScanReport, LibraryError> {
        self.thread.join().unwrap_or_else(|panic| {
            let reason = panic
                .downcast_ref::<&str>()
                .map(|s| (*s).to_owned())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown panic".to_owned());
            Err(LibraryError::Io {
                path: self.db_path,
                source: std::io::Error::other(format!("scan thread panicked: {reason}")),
            })
        })
    }
}

/// Status of `root` against `rows` and the disk (contract section 17.8).
fn status_of(rows: &[LibraryRoot], root: &LibraryRoot) -> RootStatus {
    let paths: Vec<PathBuf> = rows
        .iter()
        .filter(|r| r.id == root.id)
        .map(|r| r.path.clone())
        .collect();
    if paths.len() > 1 {
        return RootStatus::Cloned { paths };
    }
    if !root.path.is_dir() {
        return RootStatus::Absent;
    }
    if fs::symlink_metadata(root.path.join(ROOT_MARKER_NAME)).is_err() {
        return RootStatus::MarkerMissing;
    }
    match read_marker(&root.path) {
        None => RootStatus::MarkerUnreadable,
        Some(found) if found == root.id => RootStatus::Available,
        Some(found) => RootStatus::TokenMismatch { found },
    }
}

/// The token in `dir`'s marker, or `None` when absent, unreadable or malformed.
pub(crate) fn read_marker(dir: &Path) -> Option<RootId> {
    let file = File::open(dir.join(ROOT_MARKER_NAME)).ok()?;
    let mut contents = String::new();
    file.take(MARKER_READ_LIMIT)
        .read_to_string(&mut contents)
        .ok()?;
    RootId::from_marker_contents(&contents)
}

/// Create the marker: `create_new`, write, flush, sync the directory (contract
/// section 17.7). It never replaces an existing marker.
fn write_marker(dir: &Path, id: &RootId) -> Result<(), LibraryError> {
    let path = dir.join(ROOT_MARKER_NAME);
    let io = |source| LibraryError::Io {
        path: path.clone(),
        source,
    };
    let mut file = File::options()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(io)?;
    let written = file
        .write_all(id.marker_contents().as_bytes())
        .and_then(|()| durable::flush_file(&file));
    if let Err(e) = written {
        // Ours and known incomplete: left behind, it would read as malformed
        // and block every later add of this directory.
        let _ = fs::remove_file(&path);
        return Err(io(e));
    }
    durable::sync_dir(dir).map_err(io)
}

/// By canonical path, or by device and file id. A key that cannot be read counts
/// as different (contract section 17.7).
fn same_directory(row: &Path, canonical: &Path) -> bool {
    if row == canonical || fs::canonicalize(row).is_ok_and(|c| c == canonical) {
        return true;
    }
    match (durable::file_key(row), durable::file_key(canonical)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn to_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Decode lowercase hex only, so one text has one meaning.
fn from_hex(text: &str) -> Option<Vec<u8>> {
    fn nibble(b: u8) -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            _ => None,
        }
    }
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| Some(nibble(pair[0])? << 4 | nibble(pair[1])?))
        .collect()
}

fn corrupt(reason: impl Into<String>) -> LibraryError {
    LibraryError::Corrupt {
        reason: reason.into(),
    }
}

/// Parse the set (contract section 17.6). The version is read first, because a
/// newer file's body may not follow these rules.
fn parse_library(bytes: &[u8]) -> Result<Vec<LibraryRoot>, LibraryError> {
    let first = bytes.split(|&b| b == b'\n').next().unwrap_or_default();
    let header = std::str::from_utf8(first).map_err(|_| corrupt("the header is not UTF-8"))?;
    let digits = header
        .strip_prefix(LIBRARY_HEADER_PREFIX)
        .filter(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
        .ok_or_else(|| corrupt("the header is not a library header"))?;
    let version: u32 = digits
        .parse()
        .map_err(|_| corrupt("the version does not fit"))?;
    if version > LIBRARY_VERSION {
        return Err(LibraryError::VersionTooNew {
            found: version,
            supported: LIBRARY_VERSION,
        });
    }
    if version != LIBRARY_VERSION {
        return Err(corrupt("unknown version"));
    }

    let text = std::str::from_utf8(bytes).map_err(|_| corrupt("the file is not UTF-8"))?;
    let body = text
        .strip_suffix('\n')
        .ok_or_else(|| corrupt("the file does not end in a newline"))?;
    let check_at = body
        .rfind('\n')
        .map(|i| i + 1)
        .ok_or_else(|| corrupt("no check line"))?;
    let check = body[check_at..]
        .strip_prefix("check ")
        .ok_or_else(|| corrupt("no check line"))?;
    if check != blake3::hash(&bytes[..check_at]).to_hex().as_str() {
        return Err(corrupt("the check does not match"));
    }

    let mut rows = Vec::new();
    for line in body[..check_at].lines().skip(1) {
        let mut parts = line.split(' ');
        let (Some("root"), Some(token), Some(hex), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(corrupt("a line is not a root row"));
        };
        let id = RootId::parse(token).ok_or_else(|| corrupt("a token is not valid"))?;
        let raw = from_hex(hex).ok_or_else(|| corrupt("a path is not valid hex"))?;
        let path = decode_path(&raw).map_err(corrupt)?;
        rows.push(LibraryRoot { id, path });
    }
    Ok(rows)
}

fn render_library(rows: &[LibraryRoot]) -> String {
    let mut out = format!("{LIBRARY_HEADER_PREFIX}{LIBRARY_VERSION}\n");
    for row in rows {
        out.push_str(&format!(
            "root {} {}\n",
            row.id,
            to_hex(&encode_path(&row.path))
        ));
    }
    let check = blake3::hash(out.as_bytes());
    out.push_str(&format!("check {}\n", check.to_hex()));
    out
}

/// Temporary file in the same directory, flushed, renamed over the old file,
/// then the directory synced (contract section 17.6).
fn write_library(file: &Path, rows: &[LibraryRoot]) -> Result<(), LibraryError> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let dir = match file.parent() {
        Some(d) if !d.as_os_str().is_empty() => d,
        _ => Path::new("."),
    };
    fs::create_dir_all(dir).map_err(|source| LibraryError::Io {
        path: dir.to_path_buf(),
        source,
    })?;
    let temp = dir.join(format!(
        ".{LIBRARY_FILE_NAME}.{}-{}.tmp",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let written = (|| {
        let mut out = File::options().write(true).create_new(true).open(&temp)?;
        out.write_all(render_library(rows).as_bytes())?;
        durable::flush_file(&out)?;
        drop(out);
        fs::rename(&temp, file)
    })();
    if let Err(source) = written {
        let _ = fs::remove_file(&temp);
        return Err(LibraryError::Io {
            path: file.to_path_buf(),
            source,
        });
    }
    durable::sync_dir(dir).map_err(|source| LibraryError::Io {
        path: dir.to_path_buf(),
        source,
    })
}

/// Every root in row order (contract sections 17.3 and 17.8).
fn run_pass(
    rows: &[LibraryRoot],
    index: &mut CatalogIndex,
    options: &ScanOptions,
    progress: &mut dyn FnMut(ScanProgress),
) -> Result<LibraryScanReport, LibraryError> {
    let mut roots = Vec::with_capacity(rows.len());
    let mut stopped = false;
    for row in rows {
        let result = if stopped {
            RootScanResult::NotStarted
        } else {
            match status_of(rows, row) {
                RootStatus::Available => match scan_root(row, index, options, progress) {
                    Ok(result) => {
                        if let RootScanResult::Scanned { end, .. } = &result {
                            stopped = end.stop == ScanStop::Cancelled;
                        }
                        result
                    }
                    Err(e) => RootScanResult::Failed(e.to_string()),
                },
                status => RootScanResult::Unavailable(status),
            }
        };
        roots.push(RootScanReport {
            id: row.id.clone(),
            path: row.path.clone(),
            result,
        });
    }
    Ok(LibraryScanReport { roots })
}

/// One root's counters, and the report built from them.
struct Tally<'a> {
    id: &'a RootId,
    walked: u64,
    photos: u64,
    committed: u64,
}

impl Tally<'_> {
    fn report(&self, phase: ScanPhase) -> ScanProgress {
        ScanProgress {
            root: self.id.clone(),
            phase,
            walked: self.walked,
            photos: self.photos,
            committed: self.committed,
        }
    }
}

/// One root's pass: batches during the walk, then the reconcile only if the walk
/// was complete (contract section 17.3).
fn scan_root(
    row: &LibraryRoot,
    index: &mut CatalogIndex,
    options: &ScanOptions,
    progress: &mut dyn FnMut(ScanProgress),
) -> Result<RootScanResult, CatalogError> {
    index.begin_scan_pass()?;
    let root = row.path.as_path();
    let mut tally = Tally {
        id: &row.id,
        walked: 0,
        photos: 0,
        committed: 0,
    };
    let mut batch: Vec<ScannedPhoto> = Vec::with_capacity(SCAN_BATCH_PHOTOS);
    let mut deferred: Vec<ScannedPhoto> = Vec::new();

    let mut commit = |batch: &mut Vec<ScannedPhoto>,
                      tally: &mut Tally<'_>,
                      deferred: &mut Vec<ScannedPhoto>,
                      progress: &mut dyn FnMut(ScanProgress)|
     -> Result<(), CatalogError> {
        if batch.is_empty() {
            return Ok(());
        }
        let held_back = index.commit_scan_batch(root, batch)?;
        tally.committed += (batch.len() - held_back.len()) as u64;
        deferred.extend(held_back);
        batch.clear();
        progress(tally.report(ScanPhase::Walking));
        Ok(())
    };

    let scanner = Scanner::new(options.clone());
    let end = scanner.walk(root, |event| {
        match event {
            WalkEvent::Entry { walked } => {
                tally.walked = walked;
                if walked.is_multiple_of(SCAN_PROGRESS_ENTRIES) {
                    progress(tally.report(ScanPhase::Walking));
                }
            }
            WalkEvent::Photo(photo) => {
                tally.photos += 1;
                batch.push(photo);
                if batch.len() >= SCAN_BATCH_PHOTOS {
                    commit(&mut batch, &mut tally, &mut deferred, &mut *progress)?;
                }
            }
        }
        Ok(())
    })?;

    let scanned = |end: ScanEnd, relinked: usize, pruned: Vec<String>| RootScanResult::Scanned {
        end,
        relinked,
        pruned,
    };
    match end.stop {
        ScanStop::Cancelled => return Ok(scanned(end, 0, Vec::new())),
        ScanStop::Truncated => {
            commit(&mut batch, &mut tally, &mut deferred, &mut *progress)?;
            return Ok(scanned(end, 0, Vec::new()));
        }
        ScanStop::Complete => commit(&mut batch, &mut tally, &mut deferred, &mut *progress)?,
    }

    // The reconcile (17.4). One stat pass serves both steps: the rows it finds
    // absent are relink's vanished set and prune's doomed set, and no row is
    // written until it ends, so a cancel here leaves no relink and no prune.
    let cancel = options.cancel.as_ref();
    let cancelled = || cancel.is_some_and(CancelToken::is_cancelled);
    let stopped = |mut end: ScanEnd| {
        end.stop = ScanStop::Cancelled;
        Ok(scanned(end, 0, Vec::new()))
    };
    let root_ok = || read_marker(root).as_ref() == Some(&row.id);

    progress(tally.report(ScanPhase::Reconciling));
    let mut vanished = Vec::new();
    // Rows whose file is still there but whose type is now off in Options >
    // File Types. The walk no longer yields them, so they are dropped from the
    // index like a vanished row. The file and its sidecar are not touched.
    let mut switched_off: Vec<String> = Vec::new();
    for (i, candidate) in index.unwalked_rows(root)?.into_iter().enumerate() {
        if cancelled() {
            return stopped(end);
        }
        // A row under a directory the walk could not read is unknown, not gone:
        // a listable-denied but searchable directory still answers NotFound.
        let unread = end.unreadable.iter().any(|u| is_under(&candidate.path, u));
        if !unread && file_absent(&candidate.path) {
            vanished.push(candidate);
        } else if !unread
            && crate::scan::admit(Path::new(&candidate.path)).is_some_and(|a| {
                !fotella_image::extension_allowed(&options.file_types, &a.extension)
            })
        {
            switched_off.push(candidate.path.clone());
        }
        if ((i + 1) as u64).is_multiple_of(SCAN_PROGRESS_ENTRIES) {
            progress(tally.report(ScanPhase::Reconciling));
        }
    }
    if cancelled() {
        return stopped(end);
    }

    let Some(report) = index.relink_deferred(root, &deferred, &vanished, cancel, &root_ok)? else {
        return stopped(end);
    };
    tally.committed += deferred.len() as u64;
    let relinked_from: HashSet<&str> = report.relinked.iter().map(|(o, _)| o.as_str()).collect();
    let doomed: Vec<String> = vanished
        .iter()
        .filter(|v| !relinked_from.contains(v.path.as_str()))
        .map(|v| v.path.clone())
        .collect();

    // The relink has committed. The last report before the delete transaction,
    // so a row counted as committed is visible while the prune is still owed.
    progress(tally.report(ScanPhase::Reconciling));
    let mut pruned = index.prune_doomed(root, &doomed, &root_ok)?;
    pruned.extend(index.prune_switched_off(root, &switched_off, &root_ok)?);
    Ok(scanned(end, report.relinked.len(), pruned))
}
