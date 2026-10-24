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

use std::backtrace::Backtrace;
use std::fs::OpenOptions;
use std::io::Write;
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Overrides the log file for one run: a file path, used as given.
pub const PANIC_LOG_ENV: &str = "FOTELLA_PANIC_LOG";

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

/// Append `text` in one write and sync it, creating the directory if needed.
fn append(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let mut f = OpenOptions::new().create(true).append(true).open(path)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()
}
