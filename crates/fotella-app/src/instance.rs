//! WI-40: one running copy of the app per state scope.
//!
//! `main` takes an exclusive, non-blocking advisory lock on
//! `<state dir>/instance.lock` before any recovery, migration, index open or
//! journal open. The OS drops the lock when the process dies, so a crash
//! leaves no stale lock. The file holds the owner PID for diagnosis only.
//!
//! A second process in the same scope writes its file or folder argument as
//! one small file in `<state dir>/open-requests/` and exits with status 0. The
//! first process reads and removes those files on its UI tick.
//!
//! A lock call that reports the operation unsupported means the state
//! directory sits on storage that rejects advisory locks. The process then
//! refuses to start (plan version 4.1, change 4): no recovery, no migration,
//! no index, no journal, one dialog, the same line on stderr, exit status 1.
//!
//! This file is compiled into the binary and, by path, into the
//! `instance_guard` test. It names nothing else in the crate.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The lock file, in the state directory.
pub const LOCK_FILE: &str = "instance.lock";
/// The hand-off directory, in the state directory.
pub const REQUEST_DIR: &str = "open-requests";
/// The extension of a finished request file.
const REQUEST_EXT: &str = "req";
/// Sentinel payload written when a second instance launches with no file or
/// folder argument (`argument: None`), requesting that the primary instance
/// restore and focus its window.
pub const FOCUS_REQUEST: &str = "FOCUS";
/// A request not taken in this time marks a first process that is not
/// serving its tick.
pub const REQUEST_TTL: Duration = Duration::from_secs(5);

/// Test seam, read once at startup: when set to a file path, each startup
/// checkpoint appends one line to it.
pub const TRACE_ENV: &str = "FOTELLA_STARTUP_TRACE";
/// Test seam: with the trace on and this set, the process exits with status 0
/// after the library opens and before the renderer probe and the window.
pub const TRACE_STOP_ENV: &str = "FOTELLA_STARTUP_TRACE_STOP";
/// Test seam: `unsupported` makes the lock call report the operation
/// unsupported, the way a share that rejects advisory locks does.
pub const PROBE_ENV: &str = "FOTELLA_STARTUP_LOCK_PROBE";

/// What the lock call is asked to do. The seam of the acceptance tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockProbe {
    /// Ask the OS.
    Real,
    /// Report the operation unsupported without asking.
    Unsupported,
}

impl LockProbe {
    /// The probe the environment asks for.
    pub fn from_env() -> LockProbe {
        match std::env::var(PROBE_ENV).as_deref() {
            Ok("unsupported") => LockProbe::Unsupported,
            _ => LockProbe::Real,
        }
    }
}

/// The held lock. Dropping it, or the process dying, releases it.
#[derive(Debug)]
pub struct InstanceGuard {
    file: File,
    dir: PathBuf,
}

impl InstanceGuard {
    /// The state directory this guard covers.
    pub fn state_dir(&self) -> &Path {
        &self.dir
    }
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

/// What the lock attempt found.
#[derive(Debug)]
pub enum Acquire {
    /// This process owns the scope.
    Held(InstanceGuard),
    /// Another process owns the scope. The PID is `None` when the lock file
    /// cannot be read while it is locked (Windows).
    Busy { owner_pid: Option<u32> },
    /// The state directory cannot hold an advisory lock.
    Unsupported,
}

/// Take the lock on `state_dir`, creating the directory and the lock file.
/// An error means the lock could not be tried at all, and the caller refuses
/// to start the same way it does for `Unsupported`.
pub fn acquire(state_dir: &Path, probe: LockProbe) -> io::Result<Acquire> {
    fs::create_dir_all(state_dir)?;
    let path = state_dir.join(LOCK_FILE);
    let mut file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)?;
    if probe == LockProbe::Unsupported {
        return Ok(Acquire::Unsupported);
    }
    match file.try_lock() {
        Ok(()) => {
            let owner = format!("pid={}\n", std::process::id());
            let _ = file
                .set_len(0)
                .and_then(|()| file.write_all(owner.as_bytes()))
                .and_then(|()| file.sync_data());
            Ok(Acquire::Held(InstanceGuard {
                file,
                dir: state_dir.to_path_buf(),
            }))
        }
        Err(fs::TryLockError::WouldBlock) => Ok(Acquire::Busy {
            owner_pid: read_owner(&path),
        }),
        Err(fs::TryLockError::Error(e)) if is_unsupported(&e) => Ok(Acquire::Unsupported),
        Err(fs::TryLockError::Error(e)) => Err(e),
    }
}

fn read_owner(path: &Path) -> Option<u32> {
    let text = fs::read_to_string(path).ok()?;
    text.lines()
        .find_map(|l| l.strip_prefix("pid="))
        .and_then(|p| p.trim().parse().ok())
}

/// Whether `e` says the file system has no advisory locks. The same table as
/// the sidecar lock's.
fn is_unsupported(e: &io::Error) -> bool {
    if e.kind() == io::ErrorKind::Unsupported {
        return true;
    }
    let code = e.raw_os_error();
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

/// The one line the refusal shows in the dialog and writes to stderr.
pub fn unsupported_message(state_dir: &Path) -> String {
    format!(
        "Fotella cannot start: the state directory {} cannot hold the file lock that keeps a \
         second copy from running over the app's state. Give --index a directory on a local disk.",
        state_dir.display()
    )
}

/// The line for a lock call that failed for another reason.
pub fn lock_failed_message(state_dir: &Path, error: &io::Error) -> String {
    format!(
        "Fotella cannot start: the file lock in the state directory {} failed ({error}), so a \
         second copy could run over the app's state. Give --index a directory on a local disk.",
        state_dir.display()
    )
}

/// The line for a first process that does not take its requests.
pub fn stuck_message(owner_pid: Option<u32>) -> String {
    match owner_pid {
        Some(pid) => format!(
            "Fotella is already running as process {pid} and is not answering. Close it, then \
             start Fotella again."
        ),
        None => "Fotella is already running and is not answering. Close it, then start Fotella \
                 again."
            .to_owned(),
    }
}

/// What a second process did with its argument.
#[derive(Debug, PartialEq, Eq)]
pub enum HandOff {
    /// The request file now waiting for the first process.
    Written(PathBuf),
    /// The launch named nothing to open (legacy variant; no-arg launches now
    /// write a `"FOCUS"` activation request).
    #[allow(dead_code)]
    NothingToSend,
    /// An earlier request has waited past [`REQUEST_TTL`]. Nothing was written.
    Stuck,
}

/// Hand `argument` to the process that holds the lock. `now` is the clock the
/// age of earlier requests is read against.
pub fn hand_off(state_dir: &Path, argument: Option<&Path>, now: SystemTime) -> io::Result<HandOff> {
    let dir = state_dir.join(REQUEST_DIR);
    fs::create_dir_all(&dir)?;
    for entry in fs::read_dir(&dir)? {
        let path = entry?.path();
        if path.extension().and_then(|e| e.to_str()) != Some(REQUEST_EXT) {
            continue;
        }
        let age = fs::metadata(&path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .unwrap_or_default();
        if age >= REQUEST_TTL {
            return Ok(HandOff::Stuck);
        }
    }
    let payload = match argument {
        Some(argument) => path_bytes(argument),
        None => FOCUS_REQUEST.as_bytes().to_vec(),
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let stem = format!(
        "{stamp:039}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let temp = dir.join(format!(".tmp-{stem}"));
    let done = dir.join(format!("{stem}.{REQUEST_EXT}"));
    {
        // create_new: a name taken by another writer is an error, never a
        // silent overwrite.
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.write_all(&payload)?;
        file.sync_all()?;
    }
    if let Err(e) = fotella_core::rename_no_replace(&temp, &done) {
        let _ = fs::remove_file(&temp);
        return Err(e);
    }
    Ok(HandOff::Written(done))
}

/// Remove all `.req` files in `<state_dir>/open-requests/`, used during
/// stale background instance recovery.
pub fn clear_requests(state_dir: &Path) {
    let dir = state_dir.join(REQUEST_DIR);
    let Ok(read) = fs::read_dir(&dir) else {
        return;
    };
    for entry in read.filter_map(Result::ok) {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some(REQUEST_EXT) {
            let _ = fs::remove_file(&path);
        }
    }
}

/// Terminate a hung or windowless primary instance holding `instance.lock`
/// when its `.req` files have expired past `REQUEST_TTL`, then clear the
/// stale request files so the new instance can acquire `instance.lock`.
/// Returns `true` if a recovery attempt was performed.
pub fn recover_stuck_owner(state_dir: &Path, owner_pid: Option<u32>) -> bool {
    if std::env::var_os(TRACE_ENV).is_some() {
        return false;
    }
    let my_pid = std::process::id();
    let killed = match owner_pid {
        Some(pid) if pid > 0 && pid != my_pid => terminate_pid(pid),
        None => terminate_other_fotella_processes(my_pid),
        _ => false,
    };
    if killed {
        std::thread::sleep(Duration::from_millis(200));
        clear_requests(state_dir);
    }
    killed
}

#[cfg(unix)]
fn terminate_pid(pid: u32) -> bool {
    std::process::Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(windows)]
fn terminate_pid(pid: u32) -> bool {
    std::process::Command::new("taskkill")
        .args(["/F", "/PID", &pid.to_string()])
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(not(any(unix, windows)))]
fn terminate_pid(_pid: u32) -> bool {
    false
}

#[cfg(windows)]
fn terminate_other_fotella_processes(my_pid: u32) -> bool {
    let filter = format!("PID ne {my_pid}");
    std::process::Command::new("taskkill")
        .args(["/F", "/IM", "fotella.exe", "/FI", &filter])
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(not(windows))]
fn terminate_other_fotella_processes(_my_pid: u32) -> bool {
    false
}

/// Read and remove every finished request, oldest first. A request that
/// cannot be read stays in place.
pub fn take_requests(state_dir: &Path) -> Vec<PathBuf> {
    let dir = state_dir.join(REQUEST_DIR);
    let Ok(read) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = read
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some(REQUEST_EXT))
        .collect();
    files.sort();
    let mut out = Vec::new();
    for file in files {
        let Ok(bytes) = fs::read(&file) else {
            continue;
        };
        if fs::remove_file(&file).is_ok() && !bytes.is_empty() {
            out.push(path_from_bytes(bytes));
        }
    }
    out
}

#[cfg(unix)]
fn path_bytes(p: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    p.as_os_str().as_bytes().to_vec()
}

#[cfg(not(unix))]
fn path_bytes(p: &Path) -> Vec<u8> {
    p.to_string_lossy().into_owned().into_bytes()
}

#[cfg(unix)]
fn path_from_bytes(b: Vec<u8>) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    PathBuf::from(std::ffi::OsString::from_vec(b))
}

#[cfg(not(unix))]
fn path_from_bytes(b: Vec<u8>) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(&b).into_owned())
}

/// Record a startup checkpoint when the trace seam is on. The record is the
/// order the acceptance tests read.
pub fn checkpoint(step: &str) {
    if let Some(path) = std::env::var_os(TRACE_ENV) {
        if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(file, "{step}");
        }
    }
}

/// Whether the trace seam asks the process to stop after the library opens.
pub fn stop_after_startup() -> bool {
    std::env::var_os(TRACE_ENV).is_some() && std::env::var_os(TRACE_STOP_ENV).is_some()
}

/// Show `message` in one dialog and write it to stderr. The dialog is
/// skipped while the trace seam is on, so a test never waits on a person.
pub fn refuse(message: &str) {
    eprintln!("{message}");
    if std::env::var_os(TRACE_ENV).is_some() {
        return;
    }
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("Fotella cannot start")
        .set_description(message)
        .set_buttons(rfd::MessageButtons::Ok)
        .show();
}
