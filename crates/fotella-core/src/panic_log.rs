//! A panic hook that leaves the panic's message, location and backtrace in a
//! log file as well as on stderr.
//!
//! A panic raised inside an Objective-C block (winit queues event closures
//! that way on macOS) cannot unwind out of the block's `extern "C"`
//! trampoline, so the process aborts and the crash report says only
//! `abort() called`. The hook runs before that abort: once for the original
//! panic, with its message and the frame that raised it, and once more for
//! the "panic in a function that cannot unwind" that follows. Both records
//! are appended and the file is synced before the hook returns, so the
//! original message survives the abort. The hook changes nothing else: a
//! panic still unwinds or aborts exactly as it would without it.
//!
//! Where the log lives: [`PANIC_LOG_ENV`] when set, otherwise
//! `<program>-panic.log` in [`default_dir`], which is
//! `~/Library/Logs/Fotella` on macOS, `%LOCALAPPDATA%\Fotella\Logs` on
//! Windows, and `$XDG_STATE_HOME/fotella` (falling back to
//! `~/.local/state/fotella`) on Linux and other Unix.
//!
//! The log is bounded: before a record is appended, a file already at or
//! over [`MAX_LOG_BYTES`] is renamed to [`rotated_path`] (`<name>.1`),
//! replacing any earlier `.1`, so the logs never hold more than one
//! generation plus the current file. A failed rotation does not stop the
//! record being appended. [`records`] and [`is_empty_log`] read the current
//! file only. [claude-code 2026-10-31]

use std::backtrace::Backtrace;
use std::fs::OpenOptions;
use std::io::Write;
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Overrides the log file for one run: a file path, used as given.
pub const PANIC_LOG_ENV: &str = "FOTELLA_PANIC_LOG";

/// The desktop application's program name: the app installs the hook under
/// it and the interface reads [`log_path`] of it, so both name one file.
pub const APP: &str = "fotella";

/// The last record in a panic log, as the hook wrote it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastRecord {
    /// The record's `=== ... ===` line, without the markers.
    pub header: String,
    /// `panicked at <location>:` and the message, without the backtrace.
    pub text: String,
    /// How many records the file holds.
    pub records: usize,
}

/// The last record in the log at `path`; `Ok(None)` when there is no file
/// or no record in it, which is the state before any panic.
pub fn last_record(path: &Path) -> std::io::Result<Option<LastRecord>> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let starts: Vec<usize> = text
        .match_indices("=== ")
        .map(|(i, _)| i)
        .filter(|&i| i == 0 || text.as_bytes()[i - 1] == b'\n')
        .collect();
    let Some(&start) = starts.last() else {
        return Ok(None);
    };
    let mut lines = text[start..].lines();
    let header = lines
        .next()
        .unwrap_or_default()
        .trim_start_matches("=== ")
        .trim_end_matches(" ===")
        .to_owned();
    let body: Vec<&str> = lines.take_while(|l| *l != "backtrace:").collect();
    Ok(Some(LastRecord {
        header,
        text: body.join("\n").trim().to_owned(),
        records: starts.len(),
    }))
}

/// The size at or over which the log is rotated before the next record:
/// 1 MiB, room for dozens of records with full backtraces.
pub const MAX_LOG_BYTES: u64 = 1024 * 1024;

/// The single previous generation of the log at `path`: `path` with `.1`
/// appended to its file name.
pub fn rotated_path(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(".1");
    path.with_file_name(name)
}

/// Every record in the log at `path`, oldest first; empty when there is no
/// file or no record in it. Each entry's `records` is the file's total.
pub fn records(path: &Path) -> std::io::Result<Vec<LastRecord>> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let starts: Vec<usize> = text
        .match_indices("=== ")
        .map(|(i, _)| i)
        .filter(|&i| i == 0 || text.as_bytes()[i - 1] == b'\n')
        .collect();
    let total = starts.len();
    Ok(starts
        .iter()
        .enumerate()
        .map(|(n, &start)| {
            let end = starts.get(n + 1).copied().unwrap_or(text.len());
            let mut lines = text[start..end].lines();
            let header = lines
                .next()
                .unwrap_or_default()
                .trim_start_matches("=== ")
                .trim_end_matches(" ===")
                .to_owned();
            let body: Vec<&str> = lines.take_while(|l| *l != "backtrace:").collect();
            LastRecord {
                header,
                text: body.join("\n").trim().to_owned(),
                records: total,
            }
        })
        .collect())
}

/// Whether the log at `path` holds no record: true when the file is absent
/// or has none, the state of a run that never panicked.
pub fn is_empty_log(path: &Path) -> std::io::Result<bool> {
    records(path).map(|r| r.is_empty())
}

/// The directory panic logs go in by default: `~/Library/Logs/Fotella` on
/// macOS, `%LOCALAPPDATA%\Fotella\Logs` on Windows, and
/// `$XDG_STATE_HOME/fotella` (or `~/.local/state/fotella`) elsewhere.
pub fn default_dir() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Logs/Fotella"))
    }
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Fotella").join("Logs"))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        std::env::var_os("XDG_STATE_HOME")
            .map(|d| PathBuf::from(d).join("fotella"))
            .or_else(|| {
                std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state/fotella"))
            })
    }
}

/// The log file `program`'s panics go to: [`PANIC_LOG_ENV`] when set,
/// otherwise `<program>-panic.log` in [`default_dir`].
pub fn log_path(program: &str) -> Option<PathBuf> {
    match std::env::var_os(PANIC_LOG_ENV) {
        Some(p) if !p.is_empty() => Some(PathBuf::from(p)),
        _ => default_dir().map(|d| d.join(format!("{program}-panic.log"))),
    }
}

/// Install the hook for `program` and return the file it appends to, or
/// `None` when there is no home directory to put one in, in which case the
/// hook still writes the full record to stderr.
pub fn install(program: &'static str) -> Option<PathBuf> {
    let path = log_path(program);
    let file = path.clone();
    std::panic::set_hook(Box::new(move |info| {
        let text = record(program, info);
        // The file first: stderr may be a closed pipe or nowhere at all.
        let written = file.as_deref().map(|p| append(p, &text));
        let mut err = std::io::stderr().lock();
        let _ = err.write_all(text.as_bytes());
        match (written, file.as_deref()) {
            (Some(Ok(())), Some(p)) => {
                let _ = writeln!(err, "panic log: {}", p.display());
            }
            (Some(Err(e)), Some(p)) => {
                let _ = writeln!(err, "panic log: cannot write {}: {e}", p.display());
            }
            _ => {
                let _ = writeln!(err, "panic log: no log directory, stderr only");
            }
        }
        let _ = err.flush();
    }));
    path
}

/// One panic, as it is written to the log and to stderr.
fn record(program: &str, info: &PanicHookInfo<'_>) -> String {
    let payload = info.payload();
    let message = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("(a panic payload that is not a string)");
    let location = info
        .location()
        .map_or_else(|| "an unknown location".to_string(), |l| l.to_string());
    let thread = std::thread::current();
    let unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    format!(
        "=== {program} panic: pid {}, unix time {unix}, thread '{}' ===\n\
         panicked at {location}:\n{message}\nbacktrace:\n{}\n",
        std::process::id(),
        thread.name().unwrap_or("<unnamed>"),
        Backtrace::force_capture(),
    )
}

/// Append `text` in one write and sync it, creating the directory if needed,
/// after rotating a file at or over [`MAX_LOG_BYTES`]. A failed rotation is
/// ignored so the record is still written.
fn append(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    if std::fs::metadata(path).is_ok_and(|m| m.len() >= MAX_LOG_BYTES) {
        let _ = std::fs::rename(path, rotated_path(path));
    }
    let mut f = OpenOptions::new().create(true).append(true).open(path)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// F4: the hook installed under [`APP`] writes to [`log_path`] of
    /// [`APP`], the path the interface reads, and [`last_record`] returns
    /// that record's message; before any panic it returns nothing.
    #[test]
    fn the_reader_finds_what_the_hook_wrote_at_the_shared_path() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-scratch");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("panic-log-{}.log", std::process::id()));
        let _ = std::fs::remove_file(&path);
        assert_eq!(last_record(&path).unwrap(), None, "no file is no record");

        std::env::set_var(PANIC_LOG_ENV, &path);
        let before = std::panic::take_hook();
        let installed = install(APP);
        let read_at = log_path(APP);
        let caught = std::panic::catch_unwind(|| panic!("planted failure 42"));
        std::panic::set_hook(before);
        std::env::remove_var(PANIC_LOG_ENV);

        assert!(caught.is_err());
        assert_eq!(
            installed, read_at,
            "the hook's file is the file the interface reads"
        );
        let last = last_record(&path)
            .unwrap()
            .expect("the hook wrote a record");
        assert!(
            last.header.starts_with("fotella panic: pid "),
            "{}",
            last.header
        );
        assert!(last.text.starts_with("panicked at "), "{}", last.text);
        assert!(last.text.ends_with("planted failure 42"), "{}", last.text);
        assert_eq!(last.records, 1);
        std::fs::remove_file(&path).unwrap();
    }
}
