//! Fotella's own per-folder sidecar, `.fotella.ini`, and its durable publish.
//!
//! Fotella keeps a photo's edit records in `.fotella.ini` beside the photo and
//! creates or modifies no other file in the folder except the lock file
//! `.fotella.ini.lock`, which stays after the first write (see the folder
//! lock below). The recognized records are
//! the sections `fotella_edit` reads and writes for a photo:
//! `fotella.edit:<file>`, `fotella.undo:<file>` and `fotella.redo:<file>`, plus
//! the pre-rename spellings `grainfold.edit:`, `grainfold.undo:` and
//! `grainfold.redo:` that its reader still falls back to. A folder with no
//! `.fotella.ini` has an empty store.
//!
//! # The publish
//!
//! Every write of `.fotella.ini` passes through two named states, and the
//! fault hook is called as each is reached:
//!
//! 1. [`Stage::Staged`]: the intended text is written to a temp file in the
//!    same folder and fsynced. Nothing is published yet.
//! 2. [`Stage::Published`]: the temp file is renamed over `.fotella.ini` and
//!    the folder is fsynced.
//!
//! An interruption at `Staged` leaves the previous `.fotella.ini` intact and
//! a temp file behind; the next save in the folder removes it.
//!
//! # The folder lock (WI-08)
//!
//! Every read-modify-write of a sidecar goes through one helper,
//! [`with_file_lock`] (and its forms [`with_folder_lock`] and
//! [`with_two_folder_locks`]). The [`FileGuard`] it hands out is the only way
//! to write the file. The lock has two layers:
//!
//! 1. In this process: a registry of one FIFO-fair lock per target file,
//!    keyed by the canonical folder path and the file name, so every store,
//!    whatever constructed it, shares it, and waiters are served in arrival
//!    order so a busy writer cannot starve another past the deadline.
//! 2. Across processes: an advisory `File::try_lock` on the sibling file
//!    `<name>.lock` (for example `.fotella.ini.lock`). The lock file holds the
//!    owner's PID and host for diagnosis only. It is never deleted, by its
//!    holder or anyone else, so it stays in the folder after the first write.
//!
//! Both layers together wait at most [`LOCK_DEADLINE`]; then the write returns
//! [`SidecarLockError::FolderBusy`] and changes nothing. Where the file
//! system refuses the advisory lock as unsupported (exFAT on some systems,
//! some SMB shares), only the in-process lock applies and the volume root is
//! recorded once in [`cross_process_unsupported_roots`].
//!
//! A two-folder write (a move) takes both locks in canonical path order and
//! holds both across the pair. Temp files are swept only under the lock, and
//! a temp file of a live peer process on this host, or of another host with
//! a fresh mtime, is kept.

use std::cell::Cell;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime};

/// The Fotella-owned edit sidecar, one per folder beside the photos.
/// Chosen on 2026-10-30 (Phase 0 item 0.1): hidden so it travels with the
/// folder, the INI grammar so `LosslessIni` reads and writes it losslessly,
/// and a name of Fotella's own.
pub const FOTELLA_SIDECAR: &str = ".fotella.ini";

/// A state of the publish, passed to the fault hook as it is reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// The intended text is in a fsynced temp file; nothing is published.
    Staged,
    /// The temp file was renamed into place and the folder fsynced.
    Published,
}

/// A hook called at each [`Stage`]. An `Err` aborts the save there, leaving
/// the disk exactly as a crash at that point would.
pub type FaultHook = dyn Fn(Stage) -> Result<(), String> + Send + Sync;

/// The hook that never faults.
// [claude-code 2026-10-31] Only tests call this (here and through lib.rs in
// tests/phase0_integrity_e2e.rs), so the binary target sees it unused.
#[allow(dead_code)]
pub fn no_fault(_: Stage) -> Result<(), String> {
    Ok(())
}

/// The most bytes of a sidecar (or legacy `.picasa.ini`, or album book) that
/// Fotella will read: 16 MiB. This is the 1.0 contract value (WI-05). A
/// sidecar of 5,000 photos with long journals is well under 1 MiB, so the
/// bound is generous; a larger file is refused, never read and never changed.
pub const MAX_SIDECAR_BYTES: u64 = 16 * 1024 * 1024;

/// Why a sidecar could not be read.
#[derive(Debug)]
pub enum SidecarReadError {
    /// The file is larger than the limit. Its content was not used.
    TooLarge {
        path: PathBuf,
        bytes: u64,
        limit: u64,
    },
    /// Any other failure to open or read the file.
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

impl std::fmt::Display for SidecarReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge { path, bytes, limit } => write!(
                f,
                "{} is too large ({bytes} bytes, the limit is {limit}); leaving it untouched",
                path.display()
            ),
            Self::Io { path, source } => {
                write!(f, "cannot read {}: {source}", path.display())
            }
        }
    }
}

impl std::error::Error for SidecarReadError {}

/// Read at most `limit` bytes from `reader`, given the length `stat_len` that
/// a metadata call reported. A stat length over the limit is refused without
/// reading; a reader that yields more than `limit` bytes (the file grew after
/// the stat) is refused too.
fn read_bounded<R: std::io::Read>(
    path: &Path,
    reader: R,
    stat_len: u64,
    limit: u64,
) -> Result<Vec<u8>, SidecarReadError> {
    use std::io::Read;
    if stat_len > limit {
        return Err(SidecarReadError::TooLarge {
            path: path.to_path_buf(),
            bytes: stat_len,
            limit,
        });
    }
    let mut bytes = Vec::new();
    reader
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| SidecarReadError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    let got = bytes.len() as u64;
    if got > limit {
        return Err(SidecarReadError::TooLarge {
            path: path.to_path_buf(),
            bytes: got,
            limit,
        });
    }
    Ok(bytes)
}

/// The file's bytes, or `None` if it does not exist, refusing a file larger
/// than `limit` bytes.
fn read_optional_limited(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, SidecarReadError> {
    let io = |source| SidecarReadError::Io {
        path: path.to_path_buf(),
        source,
    };
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io(e)),
    };
    let stat_len = file.metadata().map_err(io)?.len();
    read_bounded(path, file, stat_len, limit).map(Some)
}

/// The file's bytes, or `None` if it does not exist. A file over
/// [`MAX_SIDECAR_BYTES`] is an error and is left untouched.
pub fn read_optional(path: &Path) -> Result<Option<Vec<u8>>, String> {
    read_optional_limited(path, MAX_SIDECAR_BYTES).map_err(|e| e.to_string())
}

/// The typed form of [`read_optional`].
// Only tests drive the typed error today, so the binary target sees it unused.
#[allow(dead_code)]
pub fn read_optional_typed(path: &Path) -> Result<Option<Vec<u8>>, SidecarReadError> {
    read_optional_limited(path, MAX_SIDECAR_BYTES)
}

/// The bytes as UTF-8 text; a sidecar is never guessed at.
pub fn utf8<'a>(path: &Path, bytes: &'a [u8]) -> Result<&'a str, String> {
    std::str::from_utf8(bytes).map_err(|e| {
        format!(
            "{} is not UTF-8 ({e}); leaving it untouched",
            path.display()
        )
    })
}

/// The folder a sidecar path lives in, `.` for a bare name.
fn folder_of(path: &Path) -> PathBuf {
    match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

static TEMPS: AtomicU64 = AtomicU64::new(0);

/// How long a writer waits for a folder lock, in-process wait and
/// cross-process polling together, before it gives up with
/// [`SidecarLockError::FolderBusy`].
pub const LOCK_DEADLINE: Duration = Duration::from_secs(5);

/// The suffix of the advisory lock file beside a target: `.fotella.ini.lock`.
pub const LOCK_SUFFIX: &str = ".lock";

/// A temp file older than this is stale whatever its owner.
const STALE_TEMP_AGE: Duration = Duration::from_secs(10 * 60);

/// The poll interval of both lock layers.
const POLL: Duration = Duration::from_millis(2);

/// The phrase every busy error carries, so a String boundary can still tell.
const FOLDER_BUSY_MARK: &str = "the folder is busy";

/// Why a folder lock could not be taken.
#[derive(Debug)]
pub enum SidecarLockError {
    /// Another writer, in this process or another, held the lock past the
    /// deadline. Nothing was written.
    FolderBusy { lock: PathBuf, waited: Duration },
    /// The lock file could not be opened or locked.
    Io {
        lock: PathBuf,
        source: std::io::Error,
    },
}

impl std::fmt::Display for SidecarLockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::FolderBusy { lock, waited } => write!(
                f,
                "{FOLDER_BUSY_MARK}: another Fotella writer held {} for {} ms; nothing was written",
                lock.display(),
                waited.as_millis()
            ),
            Self::Io { lock, source } => {
                write!(
                    f,
                    "cannot lock {}: {source}; nothing was written",
                    lock.display()
                )
            }
        }
    }
}

impl std::error::Error for SidecarLockError {}

/// Whether a String-boundary error is a [`SidecarLockError::FolderBusy`].
// Only tests ask today, so the binary target sees it unused.
#[allow(dead_code)]
pub fn is_folder_busy(message: &str) -> bool {
    message.contains(FOLDER_BUSY_MARK)
}

thread_local! {
    /// Test seam: a deadline for locks taken on this thread.
    static DEADLINE: Cell<Option<Duration>> = const { Cell::new(None) };
    /// Test seam: treat the advisory lock as unsupported on this thread.
    static FORCE_UNSUPPORTED: Cell<bool> = const { Cell::new(false) };
}

/// Restores a thread-local seam value when dropped, panics included.
struct Restore<T: Copy + 'static>(&'static std::thread::LocalKey<Cell<T>>, T);

impl<T: Copy + 'static> Drop for Restore<T> {
    fn drop(&mut self) {
        self.0.with(|c| c.set(self.1));
    }
}

/// Test seam: run `f` with every lock taken on this thread waiting at most
/// `deadline` instead of [`LOCK_DEADLINE`].
// Only tests call this, so the binary target sees it unused.
#[allow(dead_code)]
#[doc(hidden)]
pub fn with_lock_deadline<R>(deadline: Duration, f: impl FnOnce() -> R) -> R {
    let _restore = Restore(&DEADLINE, DEADLINE.with(|c| c.replace(Some(deadline))));
    f()
}

/// Test seam: run `f` as if the file system refused the advisory lock as
/// unsupported, so the in-process fallback is taken.
// Only tests call this, so the binary target sees it unused.
#[allow(dead_code)]
#[doc(hidden)]
pub fn with_os_lock_unsupported<R>(f: impl FnOnce() -> R) -> R {
    let _restore = Restore(
        &FORCE_UNSUPPORTED,
        FORCE_UNSUPPORTED.with(|c| c.replace(true)),
    );
    f()
}

/// The state of one [`FairLock`].
#[derive(Default)]
struct FairState {
    /// Whether a thread holds the lock.
    held: bool,
    /// Waiting tickets, oldest first.
    queue: VecDeque<u64>,
    /// The next ticket to hand out.
    next: u64,
}

/// A FIFO-fair in-process lock with a deadline: a thread that releases and
/// at once asks again queues behind every thread already waiting, so a busy
/// writer cannot starve another into [`SidecarLockError::FolderBusy`].
#[derive(Default)]
struct FairLock {
    state: Mutex<FairState>,
    turn: Condvar,
}

impl FairLock {
    fn state(&self) -> MutexGuard<'_, FairState> {
        // Poisoning cannot leave the state inconsistent: every change to it
        // is a single assignment or queue operation.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Wait in turn for the lock until `start` is `deadline` old.
    fn acquire(self: &Arc<Self>, start: Instant, deadline: Duration) -> Option<FairGuard> {
        let mut s = self.state();
        let ticket = s.next;
        s.next += 1;
        s.queue.push_back(ticket);
        loop {
            if !s.held && s.queue.front() == Some(&ticket) {
                s.queue.pop_front();
                s.held = true;
                // The next waiter may now be at the head; let it re-check.
                drop(s);
                self.turn.notify_all();
                return Some(FairGuard(self.clone()));
            }
            let left = deadline.saturating_sub(start.elapsed());
            if left.is_zero() {
                s.queue.retain(|t| *t != ticket);
                drop(s);
                self.turn.notify_all();
                return None;
            }
            s = match self.turn.wait_timeout(s, left) {
                Ok((g, _)) => g,
                Err(e) => e.into_inner().0,
            };
        }
    }
}

/// Releases a [`FairLock`] when dropped, a panic in the locked work included.
struct FairGuard(Arc<FairLock>);

impl Drop for FairGuard {
    fn drop(&mut self) {
        self.0.state().held = false;
        self.0.turn.notify_all();
    }
}

type Registry = Mutex<HashMap<PathBuf, Arc<FairLock>>>;

/// One in-process fair lock per canonical target file.
fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Volume roots where the advisory lock is unsupported.
fn unsupported_roots() -> &'static Mutex<BTreeSet<PathBuf>> {
    static ROOTS: OnceLock<Mutex<BTreeSet<PathBuf>>> = OnceLock::new();
    ROOTS.get_or_init(|| Mutex::new(BTreeSet::new()))
}

/// The volume roots on which cross-process sidecar safety is off, because the
/// file system refused the advisory lock as unsupported. Each root is listed
/// once; within this process, writes there are still serialized.
pub fn cross_process_unsupported_roots() -> Vec<PathBuf> {
    unsupported_roots()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .cloned()
        .collect()
}

/// The mount point holding `path`: the highest ancestor on the same device.
#[cfg(unix)]
fn volume_root(path: &Path) -> PathBuf {
    use std::os::unix::fs::MetadataExt;
    let Ok(dev) = std::fs::metadata(path).map(|m| m.dev()) else {
        return path.to_path_buf();
    };
    let mut root = path.to_path_buf();
    for parent in path.ancestors().skip(1) {
        match std::fs::metadata(parent) {
            Ok(m) if m.dev() == dev => root = parent.to_path_buf(),
            _ => break,
        }
    }
    root
}

/// The drive or share prefix of `path`.
#[cfg(not(unix))]
fn volume_root(path: &Path) -> PathBuf {
    use std::path::Component;
    path.components()
        .take_while(|c| matches!(c, Component::Prefix(_) | Component::RootDir))
        .collect()
}

fn note_unsupported(folder: &Path) {
    let root = volume_root(folder);
    let fresh = unsupported_roots()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(root.clone());
    if fresh {
        eprintln!(
            "fotella: {} does not support file locks; sidecar writes there are safe only within this process",
            root.display()
        );
    }
}

/// Whether `e` says the file system does not support the advisory lock.
fn is_unsupported(e: &std::io::Error) -> bool {
    if e.kind() == std::io::ErrorKind::Unsupported {
        return true;
    }
    let code = e.raw_os_error();
    // ENOTSUP and EOPNOTSUPP: 45 and 102 on macOS, both 95 on Linux;
    // ERROR_NOT_SUPPORTED (50) and ERROR_INVALID_FUNCTION (1) on Windows.
    #[cfg(target_os = "macos")]
    let codes: &[i32] = &[45, 102];
    #[cfg(target_os = "linux")]
    let codes: &[i32] = &[95];
    #[cfg(windows)]
    let codes: &[i32] = &[1, 50];
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    let codes: &[i32] = &[];
    code.is_some_and(|c| codes.contains(&c))
}

/// The registry key of `target`: its canonical folder joined with its name.
/// A folder that does not resolve keys by the path as given.
fn canonical_target(target: &Path) -> PathBuf {
    let folder = folder_of(target);
    let folder = folder.canonicalize().unwrap_or(folder);
    match target.file_name() {
        Some(name) => folder.join(name),
        None => folder,
    }
}

/// `target` with `suffix` appended to its file name.
fn sibling(target: &Path, suffix: &str) -> PathBuf {
    let mut name = target.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    target.with_file_name(name)
}

/// The lock held on one target file. It is the only way to write the file.
pub struct FileGuard {
    target: PathBuf,
    cross_process: bool,
}

impl FileGuard {
    /// The file this guard writes, as the caller named it.
    pub fn target(&self) -> &Path {
        &self.target
    }

    /// Whether another process is excluded too (`false` on a file system
    /// without advisory locks).
    // Only tests ask today, so the binary target sees it unused.
    #[allow(dead_code)]
    pub fn cross_process(&self) -> bool {
        self.cross_process
    }

    /// Write `text` to the target with the durable publish, calling `fault`
    /// at each [`Stage`].
    pub fn commit(
        &self,
        text: &str,
        fault: &dyn Fn(Stage) -> Result<(), String>,
    ) -> Result<(), String> {
        write_atomic_with(&self.target, text, fault)?;
        // WI-11 change 4. Every sidecar publish ends here, so the watcher
        // can tell it is Fotella's own. A sidecar is not a photo, and the
        // watcher drops it before it makes an event. This is the backstop.
        fotella_catalog::note_own_write(&self.target);
        Ok(())
    }

    /// Remove the target's temp files that an interrupted write left: see
    /// [`remove_stale_temps`].
    pub fn remove_stale_temps(&self) -> Result<(), String> {
        let name = self
            .target
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| format!("{} has no file name", self.target.display()))?;
        sweep_temps(&folder_of(&self.target), name)
    }
}

/// Take the in-process mutex and then the advisory lock of `target`, giving
/// up once `start` is `deadline` old, run `f`, and release both.
fn locked<R>(
    target: &Path,
    start: Instant,
    deadline: Duration,
    f: impl FnOnce(&FileGuard) -> R,
) -> Result<R, SidecarLockError> {
    let key = canonical_target(target);
    let lock_path = sibling(&key, LOCK_SUFFIX);
    let busy = |lock: &Path| SidecarLockError::FolderBusy {
        lock: lock.to_path_buf(),
        waited: start.elapsed(),
    };
    let fair = registry()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entry(key.clone())
        .or_default()
        .clone();
    let Some(_inproc) = fair.acquire(start, deadline) else {
        return Err(busy(&lock_path));
    };
    let io = |source| SidecarLockError::Io {
        lock: lock_path.clone(),
        source,
    };
    let force_unsupported = FORCE_UNSUPPORTED.with(Cell::get);
    let (mut file, cross_process) = loop {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .map_err(io)?;
        if force_unsupported {
            break (file, false);
        }
        match file.try_lock() {
            Ok(()) => break (file, true),
            Err(std::fs::TryLockError::WouldBlock) => {}
            Err(std::fs::TryLockError::Error(e)) if is_unsupported(&e) => break (file, false),
            Err(std::fs::TryLockError::Error(e)) => return Err(io(e)),
        }
        drop(file);
        if start.elapsed() >= deadline {
            return Err(busy(&lock_path));
        }
        std::thread::sleep(POLL);
    };
    if !cross_process {
        note_unsupported(&folder_of(&key));
    }
    // The owner, for a person diagnosing a stuck lock; nothing reads it.
    let owner = format!("pid={}\nhost={}\n", std::process::id(), host_name());
    let _ = file
        .set_len(0)
        .and_then(|()| file.write_all(owner.as_bytes()));
    let guard = FileGuard {
        target: target.to_path_buf(),
        cross_process,
    };
    let out = f(&guard);
    // The lock file is never deleted, by the holder or anyone else.
    if cross_process {
        let _ = file.unlock();
    }
    Ok(out)
}

fn deadline() -> Duration {
    DEADLINE.with(Cell::get).unwrap_or(LOCK_DEADLINE)
}

/// The typed form of [`with_file_lock`]: a busy lock is
/// [`SidecarLockError::FolderBusy`].
pub fn try_with_file_lock<R>(
    target: &Path,
    f: impl FnOnce(&FileGuard) -> R,
) -> Result<R, SidecarLockError> {
    locked(target, Instant::now(), deadline(), f)
}

/// Run the read-modify-write `f` of `target` under its lock (see the module
/// docs). The lock error becomes the String error.
pub fn with_file_lock<R>(
    target: &Path,
    f: impl FnOnce(&FileGuard) -> Result<R, String>,
) -> Result<R, String> {
    try_with_file_lock(target, f).map_err(|e| e.to_string())?
}

/// [`with_file_lock`] on the folder's `.fotella.ini`.
pub fn with_folder_lock<R>(
    folder: &Path,
    f: impl FnOnce(&FileGuard) -> Result<R, String>,
) -> Result<R, String> {
    with_file_lock(&folder.join(FOTELLA_SIDECAR), f)
}

/// Lock the `.fotella.ini` of both folders, in canonical path order, and hold
/// both across `f`, which gets the guards in argument order. The same folder
/// twice is locked once and both guards are that one.
pub fn with_two_folder_locks<R>(
    a: &Path,
    b: &Path,
    f: impl FnOnce(&FileGuard, &FileGuard) -> Result<R, String>,
) -> Result<R, String> {
    let (ta, tb) = (a.join(FOTELLA_SIDECAR), b.join(FOTELLA_SIDECAR));
    let (ka, kb) = (canonical_target(&ta), canonical_target(&tb));
    let (start, deadline) = (Instant::now(), deadline());
    if ka == kb {
        return locked(&ta, start, deadline, |g| f(g, g)).map_err(|e| e.to_string())?;
    }
    let (first, second, swapped) = if ka < kb {
        (&ta, &tb, false)
    } else {
        (&tb, &ta, true)
    };
    let nested = locked(first, start, deadline, |g1| {
        locked(second, start, deadline, |g2| {
            if swapped {
                f(g2, g1)
            } else {
                f(g1, g2)
            }
        })
    });
    match nested {
        Ok(Ok(out)) => out,
        Ok(Err(e)) | Err(e) => Err(e.to_string()),
    }
}

/// This host's name, sanitised to `[A-Za-z0-9-]` for a file name.
pub fn host_name() -> &'static str {
    static HOST: OnceLock<String> = OnceLock::new();
    HOST.get_or_init(|| {
        let raw = raw_host_name().unwrap_or_default();
        let clean: String = raw
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        if clean.is_empty() {
            "unknown-host".to_string()
        } else {
            clean
        }
    })
}

#[cfg(unix)]
unsafe extern "C" {
    fn gethostname(name: *mut std::ffi::c_char, len: usize) -> i32;
    fn kill(pid: i32, sig: i32) -> i32;
}

#[cfg(unix)]
fn raw_host_name() -> Option<String> {
    let mut buf = [0u8; 256];
    // SAFETY: `buf` is a valid writable buffer of the length passed, and
    // gethostname writes at most that many bytes into it.
    let rc = unsafe { gethostname(buf.as_mut_ptr().cast(), buf.len()) };
    if rc != 0 {
        return None;
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    Some(String::from_utf8_lossy(&buf[..end]).into_owned())
}

#[cfg(not(unix))]
fn raw_host_name() -> Option<String> {
    std::env::var("COMPUTERNAME").ok()
}

/// Whether process `pid` is alive on this host. An answer that cannot be
/// had counts as alive, so a peer's temp file is kept.
#[cfg(unix)]
fn pid_alive(pid: u32) -> bool {
    let Ok(pid) = i32::try_from(pid) else {
        return true;
    };
    // SAFETY: signal 0 sends nothing; kill only checks the process exists
    // and that we may signal it.
    let rc = unsafe { kill(pid, 0) };
    // ESRCH is 3 on macOS and Linux.
    rc == 0 || std::io::Error::last_os_error().raw_os_error() != Some(3)
}

#[cfg(windows)]
unsafe extern "system" {
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut std::ffi::c_void;
    fn GetExitCodeProcess(process: *mut std::ffi::c_void, code: *mut u32) -> i32;
    fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
}

#[cfg(windows)]
fn pid_alive(pid: u32) -> bool {
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const STILL_ACTIVE: u32 = 259;
    const ERROR_INVALID_PARAMETER: i32 = 87;
    // SAFETY: OpenProcess takes plain values and returns a handle or null.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return std::io::Error::last_os_error().raw_os_error() != Some(ERROR_INVALID_PARAMETER);
    }
    let mut code = 0u32;
    // SAFETY: `handle` is a live process handle from OpenProcess and `code`
    // is a valid out pointer.
    let ok = unsafe { GetExitCodeProcess(handle, &mut code) };
    // SAFETY: `handle` came from OpenProcess and is closed exactly once.
    unsafe { CloseHandle(handle) };
    ok == 0 || code == STILL_ACTIVE
}

#[cfg(not(any(unix, windows)))]
fn pid_alive(_pid: u32) -> bool {
    true
}

/// Write `text` to `path` durably: a same-folder temp file, fsynced, renamed
/// into place, and the folder fsynced, calling `fault` at each [`Stage`]. An
/// `Err` from `fault` returns at once with its reason and leaves the disk as
/// a crash there would: at `Staged` the temp file stays behind. Private:
/// writers reach it only through a [`FileGuard`].
fn write_atomic_with(
    path: &Path,
    text: &str,
    fault: &dyn Fn(Stage) -> Result<(), String>,
) -> Result<(), String> {
    let at = |stage: Stage| {
        fault(stage).map_err(|reason| {
            format!(
                "{}: the save stopped at {stage:?}: {reason}",
                path.display()
            )
        })
    };
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("{} has no file name", path.display()))?;
    let tmp = path.with_file_name(format!(
        "{name}.{}.{}-{}.tmp",
        host_name(),
        std::process::id(),
        TEMPS.fetch_add(1, Ordering::Relaxed)
    ));
    let io = |e: std::io::Error| format!("cannot write {}: {e}", path.display());
    let written = std::fs::File::create(&tmp)
        .and_then(|mut f| f.write_all(text.as_bytes()).and_then(|()| f.sync_all()));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(io(e));
    }
    at(Stage::Staged)?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(io(e));
    }
    sync_folder(&folder_of(path)).map_err(io)?;
    at(Stage::Published)
}

/// The raw write with no fault hook, for this file's unit tests.
#[cfg(test)]
fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    write_atomic_with(path, text, &no_fault)
}

/// Write `text` to `path` with the durable publish and no fault hook, under
/// the target's lock. The integration tests' entry point.
// [claude-code 2026-11-10] Only tests call this (through lib.rs), so the
// binary target sees it unused. It takes the lock like every other writer.
#[allow(dead_code)]
pub fn publish(path: &Path, text: &str) -> Result<(), String> {
    with_file_lock(path, |guard| guard.commit(text, &no_fault))
}

/// Make a rename in `dir` durable. On Unix the directory itself is fsynced.
/// Inference: Windows cannot open a directory for fsync through `std`, and
/// NTFS journals the rename's metadata, so there it is a no-op.
fn sync_folder(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        std::fs::File::open(dir)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}

/// Remove temp files an interrupted write of `.fotella.ini` left in `dir`,
/// taking the folder lock first. See [`FileGuard::remove_stale_temps`] to
/// sweep while already holding it.
///
/// Only names `.fotella.ini.<host>.<pid>-<n>.tmp`, and the pre-WI-08
/// `.fotella.ini.<pid>-<n>.tmp`, are touched. One is removed when:
/// - it has no host part (an older Fotella, which took no lock), or
/// - its host is this host and its PID is this process (the lock proves no
///   write of ours is in flight) or is not alive, or
/// - its mtime is older than ten minutes (any host).
///
/// A temp file of a live peer on this host, or of another host with a fresh
/// mtime, is kept.
// Only tests call this form; writers sweep through their guard. The binary
// target sees it unused.
#[allow(dead_code)]
pub fn remove_stale_temps(dir: &Path) -> Result<(), String> {
    with_folder_lock(dir, |guard| guard.remove_stale_temps())
}

/// Whether the temp file `middle` (the part between `<name>.` and `.tmp`)
/// at `path` is stale. See [`remove_stale_temps`].
fn temp_is_stale(path: &Path, middle: &str) -> bool {
    let old = || {
        std::fs::metadata(path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| SystemTime::now().duration_since(t).ok())
            .is_some_and(|age| age > STALE_TEMP_AGE)
    };
    let Some((host, counter)) = middle.rsplit_once('.') else {
        // No host part: written before the lock existed.
        return true;
    };
    let pid = counter
        .split_once('-')
        .and_then(|(pid, _)| pid.parse::<u32>().ok());
    match pid {
        Some(pid) if host == host_name() => pid == std::process::id() || !pid_alive(pid) || old(),
        _ => old(),
    }
}

/// Remove the stale temp files of `name` in `dir`. Call only under its lock.
fn sweep_temps(dir: &Path, name: &str) -> Result<(), String> {
    let prefix = format!("{name}.");
    let entries =
        std::fs::read_dir(dir).map_err(|e| format!("cannot list {}: {e}", dir.display()))?;
    for entry in entries.flatten() {
        let file = entry.file_name();
        let file = file.to_string_lossy();
        let Some(middle) = file
            .strip_prefix(&prefix)
            .and_then(|rest| rest.strip_suffix(".tmp"))
        else {
            continue;
        };
        if temp_is_stale(&entry.path(), middle) {
            match std::fs::remove_file(entry.path()) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    return Err(format!(
                        "cannot remove stale {}: {e}",
                        entry.path().display()
                    ))
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tempdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gf-sidecar-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A file of someone else's in the folder. Fotella must never touch it.
    const NOTES: &str = "[album]\r\nname=Trip\r\n[a.jpg]\r\nstar=yes\r\n";

    fn temps(dir: &Path) -> usize {
        std::fs::read_dir(dir)
            .unwrap()
            .filter(|e| {
                e.as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".tmp")
            })
            .count()
    }

    #[test]
    fn a_publish_writes_only_its_own_file_and_leaves_no_temp() {
        let dir = tempdir("clean");
        std::fs::write(dir.join("notes.ini"), NOTES).unwrap();
        let path = dir.join(FOTELLA_SIDECAR);
        write_atomic(&path, "[fotella.edit:a.jpg]\r\nexposure=1\r\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "[fotella.edit:a.jpg]\r\nexposure=1\r\n"
        );
        assert_eq!(
            std::fs::read(dir.join("notes.ini")).unwrap(),
            NOTES.as_bytes()
        );
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_publish_stopped_at_each_stage_leaves_other_files_identical() {
        for stage in [Stage::Staged, Stage::Published] {
            let dir = tempdir(&format!("fault-{stage:?}"));
            std::fs::write(dir.join("notes.ini"), NOTES).unwrap();
            let path = dir.join(FOTELLA_SIDECAR);
            write_atomic(&path, "old\r\n").unwrap();
            let stop = |s: Stage| {
                if s == stage {
                    Err("injected".to_string())
                } else {
                    Ok(())
                }
            };
            let err = write_atomic_with(&path, "new\r\n", &stop).unwrap_err();
            assert!(err.contains("injected"), "{err}");
            let want = match stage {
                Stage::Staged => "old\r\n",
                Stage::Published => "new\r\n",
            };
            assert_eq!(std::fs::read_to_string(&path).unwrap(), want, "{stage:?}");
            assert_eq!(
                temps(&dir),
                usize::from(stage == Stage::Staged),
                "{stage:?}"
            );
            assert_eq!(
                std::fs::read(dir.join("notes.ini")).unwrap(),
                NOTES.as_bytes(),
                "{stage:?}"
            );
            remove_stale_temps(&dir).unwrap();
            assert_eq!(temps(&dir), 0);
            assert_eq!(
                std::fs::read(dir.join("notes.ini")).unwrap(),
                NOTES.as_bytes()
            );
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    #[test]
    fn read_optional_refuses_oversized_without_reading() {
        let dir = tempdir("oversized");
        let path = dir.join(FOTELLA_SIDECAR);
        let f = std::fs::File::create(&path).unwrap();
        f.set_len(MAX_SIDECAR_BYTES + 1).unwrap();
        drop(f);
        match read_optional_typed(&path) {
            Err(SidecarReadError::TooLarge {
                path: p,
                bytes,
                limit,
            }) => {
                assert_eq!(p, path);
                assert_eq!(bytes, MAX_SIDECAR_BYTES + 1);
                assert_eq!(limit, MAX_SIDECAR_BYTES);
            }
            other => panic!("expected TooLarge, got {other:?}"),
        }
        let text = read_optional(&path).unwrap_err();
        assert!(text.contains(FOTELLA_SIDECAR), "{text}");
        assert!(text.contains("untouched"), "{text}");
        assert_eq!(
            std::fs::metadata(&path).unwrap().len(),
            MAX_SIDECAR_BYTES + 1
        );
        assert!(read_optional(&dir.join("absent.ini")).unwrap().is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn read_optional_catches_growth_after_stat() {
        use std::io::Read;
        let path = Path::new("grown.ini");
        // The stat said 4 bytes; the reader then yields 20, over a limit of 8.
        let grown = std::io::repeat(b'x').take(20);
        match read_bounded(path, grown, 4, 8) {
            Err(SidecarReadError::TooLarge { bytes, limit, .. }) => {
                assert_eq!(limit, 8);
                assert_eq!(bytes, 9);
            }
            other => panic!("expected TooLarge, got {other:?}"),
        }
        let exact = std::io::repeat(b'y').take(8);
        assert_eq!(read_bounded(path, exact, 8, 8).unwrap(), vec![b'y'; 8]);
    }

    #[test]
    fn stale_temp_removal_touches_only_its_own_temp_files() {
        let dir = tempdir("stale");
        std::fs::write(dir.join("keep.txt.1-1.tmp"), "theirs").unwrap();
        std::fs::write(dir.join(".fotella.ini.1-1.tmp"), "ours").unwrap();
        remove_stale_temps(&dir).unwrap();
        assert!(dir.join("keep.txt.1-1.tmp").exists());
        assert!(!dir.join(".fotella.ini.1-1.tmp").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
