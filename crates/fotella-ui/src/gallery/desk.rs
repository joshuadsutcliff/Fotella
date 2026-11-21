//! The bridge to the desktop: reveal a file in the file manager, open it in
//! the system's default application, move it to the system Trash and put it
//! back. The gallery holds it as a trait object, so tests run against a fake
//! and never drive Finder or the real Trash.
//!
//! Every call answers whether it worked. A launch that fails says why, and
//! the gallery prints that in its status line rather than appearing to
//! succeed.

use std::path::{Path, PathBuf};
use std::process::Command;

fn restore_no_replace(from: &Path, to: &Path) -> Result<(), String> {
    fotella_core::rename_no_replace(from, to).map_err(|e| e.to_string())
}

#[cfg(test)]
fn restore_no_replace_with(
    from: &Path,
    to: &Path,
    before_move: impl FnOnce() -> std::io::Result<()>,
) -> Result<(), String> {
    fotella_core::rename_no_replace_with(from, to, before_move).map_err(|e| e.to_string())
}

/// The trash undo journal's file name, in the state directory (WI-18, WI-41).
pub const TRASH_UNDO_JOURNAL: &str = "trash-undo.journal";

/// The trash undo journal's 7 byte magic.
const TRASH_JOURNAL_MAGIC: [u8; 7] = *b"FOTTRSH";

/// One photo moved to the Trash, keyed by path. It survives a restart and a
/// library reload, because nothing in it is an index into the grid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrashRecord {
    /// Where the photo was.
    pub original: PathBuf,
    /// Where the system's Trash put it, as the system reported.
    pub trashed: PathBuf,
    /// Seconds since the Unix epoch when it moved.
    pub deleted_at: u64,
    /// Its byte length when it moved.
    pub size: u64,
    /// Its modification time when it moved, in seconds since the epoch.
    pub mtime: u64,
}

/// One journal record.
#[derive(Debug, Clone, PartialEq, Eq)]
enum TrashEntry {
    /// A photo moved to the Trash as part of delete `batch`.
    Trashed { batch: u64, rec: TrashRecord },
    /// The photo of a `Trashed` record is back, or can no longer come back.
    /// Undo forgets it.
    Settled { original: PathBuf, trashed: PathBuf },
}

const TAG_TRASHED: u8 = 1;
const TAG_SETTLED: u8 = 2;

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
fn path_from(bytes: &[u8]) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(bytes)))
}

#[cfg(not(unix))]
fn path_from(bytes: &[u8]) -> Option<PathBuf> {
    std::str::from_utf8(bytes).ok().map(PathBuf::from)
}

fn put_path(out: &mut Vec<u8>, p: &Path) {
    let b = path_bytes(p);
    out.extend_from_slice(&(b.len() as u32).to_le_bytes());
    out.extend_from_slice(&b);
}

impl fotella_core::journal::JournalRecord for TrashEntry {
    const LABEL: &'static str = "trash undo journal";
    const MAGIC: [u8; 7] = TRASH_JOURNAL_MAGIC;

    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        match self {
            TrashEntry::Trashed { batch, rec } => {
                out.push(TAG_TRASHED);
                for n in [*batch, rec.deleted_at, rec.size, rec.mtime] {
                    out.extend_from_slice(&n.to_le_bytes());
                }
                put_path(&mut out, &rec.original);
                put_path(&mut out, &rec.trashed);
            }
            TrashEntry::Settled { original, trashed } => {
                out.push(TAG_SETTLED);
                put_path(&mut out, original);
                put_path(&mut out, trashed);
            }
        }
        out
    }

    fn decode(payload: &[u8]) -> Option<Self> {
        let mut c = Cursor { b: payload, pos: 0 };
        let entry = match c.take(1)?[0] {
            TAG_TRASHED => {
                let batch = c.u64()?;
                let deleted_at = c.u64()?;
                let size = c.u64()?;
                let mtime = c.u64()?;
                let original = c.path()?;
                let trashed = c.path()?;
                TrashEntry::Trashed {
                    batch,
                    rec: TrashRecord {
                        original,
                        trashed,
                        deleted_at,
                        size,
                        mtime,
                    },
                }
            }
            TAG_SETTLED => TrashEntry::Settled {
                original: c.path()?,
                trashed: c.path()?,
            },
            _ => return None,
        };
        // A payload with bytes left over is not one this build wrote.
        (c.pos == payload.len()).then_some(entry)
    }
}

/// A read position in a record payload.
struct Cursor<'a> {
    b: &'a [u8],
    pos: usize,
}

impl Cursor<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> {
        let out = self.b.get(self.pos..self.pos.checked_add(n)?)?;
        self.pos += n;
        Some(out)
    }

    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    fn path(&mut self) -> Option<PathBuf> {
        let n = u32::from_le_bytes(self.take(4)?.try_into().ok()?) as usize;
        path_from(self.take(n)?)
    }
}

/// The deletes Undo Delete can still put back, oldest first, from the
/// journal's records: every `Trashed` record with no later `Settled` record
/// for the same paths, grouped by batch.
fn pending(entries: &[TrashEntry]) -> Vec<(u64, Vec<TrashRecord>)> {
    let mut batches: Vec<(u64, Vec<TrashRecord>)> = Vec::new();
    for entry in entries {
        match entry {
            TrashEntry::Trashed { batch, rec } => match batches.last_mut() {
                Some((b, recs)) if b == batch => recs.push(rec.clone()),
                _ => batches.push((*batch, vec![rec.clone()])),
            },
            TrashEntry::Settled { original, trashed } => {
                for (_, recs) in &mut batches {
                    recs.retain(|r| !(&r.original == original && &r.trashed == trashed));
                }
            }
        }
    }
    batches.retain(|(_, recs)| !recs.is_empty());
    batches
}

/// A journal opened: the handle, the deletes it can still undo oldest first,
/// and a note when a damaged journal was set aside.
pub type OpenedTrashJournal = (TrashJournal, Vec<Vec<TrashRecord>>, Option<String>);

/// The trash undo journal: the shared `Journal` type of WI-06 at
/// `state_dir()/trash-undo.journal`. One handle per process holds its lock.
pub struct TrashJournal {
    journal: fotella_core::journal::Journal<TrashEntry>,
    next_batch: u64,
}

impl TrashJournal {
    /// Open the journal at `path`, and the deletes it can still undo, oldest
    /// first. A corrupt journal is set aside, never truncated, and the second
    /// value says so.
    pub fn open(path: &Path) -> Result<OpenedTrashJournal, String> {
        let opened = fotella_core::journal::Journal::<TrashEntry>::open_for_append(path)
            .map_err(|e| e.to_string())?;
        let note = opened.corrupt.map(|s| {
            format!(
                "The trash undo journal was damaged and was set aside at {}",
                s.preserved.display()
            )
        });
        let next_batch = opened
            .records
            .iter()
            .filter_map(|e| match e {
                TrashEntry::Trashed { batch, .. } => Some(batch + 1),
                TrashEntry::Settled { .. } => None,
            })
            .max()
            .unwrap_or(0);
        let batches = pending(&opened.records)
            .into_iter()
            .map(|(_, recs)| recs)
            .collect();
        Ok((
            TrashJournal {
                journal: opened.journal,
                next_batch,
            },
            batches,
            note,
        ))
    }

    fn append(&mut self, entry: &TrashEntry) -> Result<(), String> {
        self.journal
            .append(entry, None)
            .map_err(|f| format!("trash undo journal: {}", f.error))
    }

    /// Record one delete. Each record is written before the call returns.
    pub fn trashed(&mut self, recs: &[TrashRecord]) -> Result<(), String> {
        let batch = self.next_batch;
        self.next_batch += 1;
        for rec in recs {
            self.append(&TrashEntry::Trashed {
                batch,
                rec: rec.clone(),
            })?;
        }
        Ok(())
    }

    /// Record that `rec` is back, or can no longer come back.
    pub fn settled(&mut self, rec: &TrashRecord) -> Result<(), String> {
        self.append(&TrashEntry::Settled {
            original: rec.original.clone(),
            trashed: rec.trashed.clone(),
        })
    }
}

/// The record of `path` about to move to the Trash: its size and mtime now.
pub fn record_before_trash(path: &Path) -> (u64, u64) {
    let meta = std::fs::metadata(path).ok();
    let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
    let mtime = meta
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    (size, mtime)
}

/// Seconds since the Unix epoch now.
pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The desktop operations the gallery uses.
pub(super) trait Desk: Send + Sync {
    /// Show these files selected in the file manager.
    fn reveal(&self, paths: &[PathBuf]) -> Result<(), String>;
    /// Open these files in the application the system chose for each.
    fn open(&self, paths: &[PathBuf]) -> Result<(), String>;
    /// Compose a new message in the system mail client with these files
    /// attached. See [`MailHandoff`].
    fn email(&self, files: &[PathBuf]) -> Result<MailHandoff, String>;
    /// Make this picture the desktop background (Picasa Set as Desktop).
    fn set_wallpaper(&self, file: &Path) -> Result<(), String>;
    /// Whether [`Desk::set_wallpaper`] works on this system.
    fn can_set_wallpaper(&self) -> bool {
        true
    }
    /// Whether [`Desk::trash`] works on this system.
    fn can_trash(&self) -> bool;
    /// Move `path` to the system Trash; the path it now has there.
    fn trash(&self, path: &Path) -> Result<PathBuf, String>;
    /// Move a trashed file at `from` back to `to`, never over a file there.
    fn restore(&self, from: &Path, to: &Path) -> Result<(), String> {
        restore_no_replace(from, to)
    }
}

/// What [`Desk::email`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MailHandoff {
    /// A new message with the files attached is open in the mail client.
    Composed,
    /// The platform has no way to attach files here (Windows: MAPI is out of
    /// scope), so the folder holding the files was opened for the user to
    /// drag them into a message.
    #[cfg_attr(not(windows), allow(dead_code))]
    FolderOpened,
}

/// The `osascript` arguments that make a Mail.app message with `files`
/// attached. The paths travel as `argv`, never spliced into the script text,
/// so a quote or backslash in a file name cannot change the script.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn mail_script_args(files: &[PathBuf]) -> Vec<std::ffi::OsString> {
    let lines = [
        "on run argv",
        "tell application \"Mail\"",
        "set m to make new outgoing message with properties {visible:true}",
        "repeat with f in argv",
        "tell m to make new attachment with properties {file name:(POSIX file (contents of f))} at after the last paragraph of content",
        "end repeat",
        "activate",
        "end tell",
        "end run",
    ];
    let mut args = Vec::new();
    for l in lines {
        args.push("-e".into());
        args.push(l.into());
    }
    args.extend(files.iter().map(|p| p.as_os_str().to_owned()));
    args
}

/// macOS hand-off through `run`: an AppleScript that makes a new outgoing
/// Mail.app message with each file attached. This is the most reliable route:
/// `open -a Mail <files>` only opens the files in Mail for some types and does
/// not start a message. If the script fails (no Mail.app, or Automation
/// permission refused) it falls back to `open -a Mail`, then reports the
/// first error. Cfg-free, with the runner passed in, so it is tested anywhere.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn mac_mail(files: &[PathBuf], run: Runner<'_>) -> Result<MailHandoff, String> {
    let owned = mail_script_args(files);
    let args: Vec<&std::ffi::OsStr> = owned.iter().map(|a| a.as_os_str()).collect();
    match run("/usr/bin/osascript", &args) {
        Ok(()) => Ok(MailHandoff::Composed),
        Err(first) => {
            let mut fallback: Vec<&std::ffi::OsStr> = vec!["-a".as_ref(), "Mail".as_ref()];
            fallback.extend(files.iter().map(|p| p.as_os_str()));
            run("/usr/bin/open", &fallback)
                .map(|()| MailHandoff::Composed)
                .map_err(|_| first)
        }
    }
}

/// Linux hand-off through `run`: `xdg-email --attach <file>` per file, which
/// opens the user's default mail client on a new message.
#[cfg_attr(any(target_os = "macos", windows), allow(dead_code))]
fn linux_mail(files: &[PathBuf], run: Runner<'_>) -> Result<MailHandoff, String> {
    let mut args: Vec<&std::ffi::OsStr> = Vec::new();
    for f in files {
        args.push("--attach".as_ref());
        args.push(f.as_os_str());
    }
    run("xdg-email", &args).map(|()| MailHandoff::Composed)
}

/// The `osascript` arguments that set the desktop picture on every desktop.
/// The path travels as `argv`, never spliced into the script text, so a quote
/// or backslash in the folder name cannot change the script.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn wallpaper_script_args(file: &Path) -> Vec<std::ffi::OsString> {
    let lines = [
        "on run argv",
        "set p to item 1 of argv",
        "tell application \"System Events\" to tell every desktop to set picture to POSIX file p",
        "end run",
    ];
    let mut args = Vec::new();
    for l in lines {
        args.push("-e".into());
        args.push(l.into());
    }
    args.push(file.as_os_str().to_owned());
    args
}

/// macOS Set as Desktop through `run`. macOS may ask once for permission to
/// control System Events (Automation); a refusal comes back as the error.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn mac_wallpaper(file: &Path, run: Runner<'_>) -> Result<(), String> {
    let owned = wallpaper_script_args(file);
    let args: Vec<&std::ffi::OsStr> = owned.iter().map(|a| a.as_os_str()).collect();
    run("/usr/bin/osascript", &args)
}

/// Linux (GNOME) Set as Desktop through `run`: `gsettings set
/// org.gnome.desktop.background picture-uri` and `picture-uri-dark`, with a
/// percent-encoded `file://` URI. Each key is its own argv, so the path never
/// reaches a shell.
#[cfg_attr(any(target_os = "macos", windows), allow(dead_code))]
fn linux_wallpaper(file: &Path, run: Runner<'_>) -> Result<(), String> {
    let uri = file_uri(file);
    for key in ["picture-uri", "picture-uri-dark"] {
        run(
            "gsettings",
            &[
                "set".as_ref(),
                "org.gnome.desktop.background".as_ref(),
                key.as_ref(),
                uri.as_ref(),
            ],
        )?;
    }
    Ok(())
}

/// Why Set as Desktop is off on Windows.
pub const NO_WALLPAPER_REASON: &str =
    "Setting the desktop picture is supported on macOS and Linux (GNOME) only in this build";

/// Why Delete from Disk is off on a platform with no Trash in this build.
pub const NO_TRASH_REASON: &str =
    "Moving to the Trash is supported on macOS and Linux only in this build";

/// The real desktop.
///
/// - macOS: Finder and the default applications through `open`, and
///   NSFileManager's trash.
/// - Linux: Reveal asks the file manager over D-Bus
///   (`org.freedesktop.FileManager1.ShowItems` through `gdbus`) and falls
///   back to `xdg-open` on the folder. Open uses `xdg-open`. Delete follows
///   the freedesktop Trash specification in the home Trash.
/// - Windows: Reveal runs `explorer.exe /select,<path>`. Open calls
///   `ShellExecuteW` with the `open` verb, never `cmd.exe /c start`. No
///   `xdg-open` call is compiled. Delete to the Recycle Bin is not built yet,
///   so `can_trash` is false there.
pub(super) struct SystemDesk;

// Windows reaches the shell through `windows`, so only the tests call this
// there.
#[cfg_attr(windows, allow(dead_code))]
fn run(program: &str, args: &[&std::ffi::OsStr]) -> Result<(), String> {
    let out = Command::new(program)
        .args(args)
        .output()
        .map_err(|e| format!("{program} did not start: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        Err(if err.is_empty() {
            format!("{program} exited with {}", out.status)
        } else {
            err
        })
    }
}

impl Desk for SystemDesk {
    #[cfg(target_os = "macos")]
    fn reveal(&self, paths: &[PathBuf]) -> Result<(), String> {
        let mut args: Vec<&std::ffi::OsStr> = vec!["-R".as_ref()];
        args.extend(paths.iter().map(|p| p.as_os_str()));
        run("/usr/bin/open", &args)
    }

    #[cfg(windows)]
    fn reveal(&self, paths: &[PathBuf]) -> Result<(), String> {
        paths.iter().try_for_each(|p| windows::reveal(p))
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    fn reveal(&self, paths: &[PathBuf]) -> Result<(), String> {
        freedesktop_reveal(paths, &run)
    }

    #[cfg(target_os = "macos")]
    fn open(&self, paths: &[PathBuf]) -> Result<(), String> {
        let args: Vec<&std::ffi::OsStr> = paths.iter().map(|p| p.as_os_str()).collect();
        run("/usr/bin/open", &args)
    }

    #[cfg(windows)]
    fn open(&self, paths: &[PathBuf]) -> Result<(), String> {
        paths.iter().try_for_each(|p| windows::open(p))
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    fn open(&self, paths: &[PathBuf]) -> Result<(), String> {
        paths
            .iter()
            .try_for_each(|p| run("xdg-open", &[p.as_os_str()]))
    }

    #[cfg(target_os = "macos")]
    fn set_wallpaper(&self, file: &Path) -> Result<(), String> {
        mac_wallpaper(file, &run)
    }

    #[cfg(windows)]
    fn set_wallpaper(&self, _file: &Path) -> Result<(), String> {
        Err(NO_WALLPAPER_REASON.into())
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    fn set_wallpaper(&self, file: &Path) -> Result<(), String> {
        linux_wallpaper(file, &run)
    }

    fn can_set_wallpaper(&self) -> bool {
        !cfg!(windows)
    }

    #[cfg(target_os = "macos")]
    fn email(&self, files: &[PathBuf]) -> Result<MailHandoff, String> {
        mac_mail(files, &run)
    }

    #[cfg(windows)]
    fn email(&self, files: &[PathBuf]) -> Result<MailHandoff, String> {
        // MAPI is out of scope: open the folder so the files can be dragged
        // into a message.
        let dir = files
            .first()
            .and_then(|f| f.parent())
            .ok_or("no files to send")?;
        windows::open(dir).map(|()| MailHandoff::FolderOpened)
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    fn email(&self, files: &[PathBuf]) -> Result<MailHandoff, String> {
        linux_mail(files, &run)
    }

    fn can_trash(&self) -> bool {
        cfg!(any(target_os = "macos", target_os = "linux", windows))
    }

    #[cfg(target_os = "macos")]
    fn trash(&self, path: &Path) -> Result<PathBuf, String> {
        macos::trash(path)
    }

    #[cfg(target_os = "linux")]
    fn trash(&self, path: &Path) -> Result<PathBuf, String> {
        let home = data_home().ok_or("no home directory for the Trash")?;
        freedesktop::trash(path, &home, std::time::SystemTime::now())
    }

    #[cfg(windows)]
    fn trash(&self, path: &Path) -> Result<PathBuf, String> {
        let home = std::env::var_os("LOCALAPPDATA")
            .map(|p| PathBuf::from(p).join("Fotella"))
            .or_else(|| {
                std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("Fotella"))
            })
            .ok_or("no LocalAppData directory for Trash staging")?;
        windows::trash(path, &home, std::time::SystemTime::now())
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    fn trash(&self, _path: &Path) -> Result<PathBuf, String> {
        Err(NO_TRASH_REASON.into())
    }

    #[cfg(target_os = "linux")]
    fn restore(&self, from: &Path, to: &Path) -> Result<(), String> {
        freedesktop::restore(from, to)
    }

    #[cfg(windows)]
    fn restore(&self, from: &Path, to: &Path) -> Result<(), String> {
        freedesktop::restore(from, to)
    }
}

/// A program runner: the program and its arguments, and whether it worked.
type Runner<'a> = &'a dyn Fn(&str, &[&std::ffi::OsStr]) -> Result<(), String>;

/// Linux Reveal through `run`: ask the file manager over D-Bus
/// (`org.freedesktop.FileManager1.ShowItems`, through `gdbus`) to show the
/// file selected, and when nothing answers open its folder with `xdg-open`.
/// Cfg-free, with the runner passed in, so it is tested on every host.
#[cfg_attr(any(target_os = "macos", windows), allow(dead_code))]
fn freedesktop_reveal(paths: &[PathBuf], run: Runner<'_>) -> Result<(), String> {
    for p in paths {
        let items = format!("['{}']", file_uri(p));
        let shown = run(
            "gdbus",
            &[
                "call".as_ref(),
                "--session".as_ref(),
                "--dest".as_ref(),
                "org.freedesktop.FileManager1".as_ref(),
                "--object-path".as_ref(),
                "/org/freedesktop/FileManager1".as_ref(),
                "--method".as_ref(),
                "org.freedesktop.FileManager1.ShowItems".as_ref(),
                items.as_ref(),
                "".as_ref(),
            ],
        );
        if shown.is_err() {
            let dir = p.parent().unwrap_or(p);
            run("xdg-open", &[dir.as_os_str()])?;
        }
    }
    Ok(())
}

/// `$XDG_DATA_HOME`, else `$HOME/.local/share`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn data_home() -> Option<PathBuf> {
    match std::env::var_os("XDG_DATA_HOME") {
        Some(d) if !d.is_empty() => Some(PathBuf::from(d)),
        _ => std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")),
    }
}

/// Percent-encode `s` as RFC 3986 path text: unreserved bytes and `/` pass.
fn percent_path(s: &[u8]) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn os_bytes(p: &Path) -> Vec<u8> {
    path_bytes(p)
}

/// The `file://` URI of an absolute path.
#[cfg_attr(any(target_os = "macos", windows), allow(dead_code))]
fn file_uri(p: &Path) -> String {
    format!("file://{}", percent_path(&os_bytes(p)))
}

/// The freedesktop Trash specification, home Trash only: the photo moves to
/// `<data home>/Trash/files/<name>` beside `info/<name>.trashinfo`, which
/// records its original path and deletion date. Cfg-free, with the data home
/// passed in, so it is tested on every host. A photo on another volume is
/// refused, because the per-volume `$topdir/.Trash-$uid` is not built.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) mod freedesktop {
    use std::fs::OpenOptions;
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::time::SystemTime;

    /// `YYYY-MM-DDThh:mm:ss` for `t`, in UTC.
    pub fn deletion_date(t: SystemTime) -> String {
        let secs = t
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let (days, rem) = (secs / 86_400, secs % 86_400);
        // Days to civil date (Howard Hinnant's algorithm).
        let z = days as i64 + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = yoe + era * 400 + i64::from(month <= 2);
        format!(
            "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
            rem / 3600,
            rem % 3600 / 60,
            rem % 60
        )
    }

    fn make_dir(dir: &Path) -> Result<(), String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        }
        Ok(())
    }

    /// Move `path` into the home Trash under `data_home`; the path it now
    /// has there. The `.trashinfo` is created first, exclusively, so two
    /// trashes never take one name. If the move fails it is removed again.
    pub fn trash(path: &Path, data_home: &Path, now: SystemTime) -> Result<PathBuf, String> {
        let original = std::path::absolute(path).map_err(|e| e.to_string())?;
        let name = original
            .file_name()
            .ok_or("the path names no file")?
            .to_os_string();
        let trash = data_home.join("Trash");
        let (files, info) = (trash.join("files"), trash.join("info"));
        make_dir(&files)?;
        make_dir(&info)?;
        let body = format!(
            "[Trash Info]\nPath={}\nDeletionDate={}\n",
            super::percent_path(&super::os_bytes(&original)),
            deletion_date(now)
        );
        for n in 1..10_000u32 {
            let mut entry = name.clone();
            if n > 1 {
                entry.push(format!(" {n}"));
            }
            let mut info_name = entry.clone();
            info_name.push(".trashinfo");
            let info_path = info.join(&info_name);
            let target = files.join(&entry);
            let mut file = match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&info_path)
            {
                Ok(f) => f,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("{}: {e}", info_path.display())),
            };
            if target.exists() {
                drop(file);
                let _ = std::fs::remove_file(&info_path);
                continue;
            }
            let written = file
                .write_all(body.as_bytes())
                .and_then(|()| file.sync_all());
            drop(file);
            let moved = written.and_then(|()| std::fs::rename(&original, &target));
            return match moved {
                Ok(()) => Ok(target),
                Err(e) => {
                    let _ = std::fs::remove_file(&info_path);
                    Err(if e.kind() == std::io::ErrorKind::CrossesDevices {
                        "the photo is on another volume, and only the home Trash is supported in this build".to_string()
                    } else {
                        e.to_string()
                    })
                }
            };
        }
        Err("the Trash has no free name for this photo".into())
    }

    /// Move a trashed photo at `from` back to `to`, never over a file there,
    /// then remove its `.trashinfo`.
    pub fn restore(from: &Path, to: &Path) -> Result<(), String> {
        super::restore_no_replace(from, to)?;
        if let (Some(files), Some(name)) = (from.parent(), from.file_name()) {
            if files.file_name().is_some_and(|f| f == "files") {
                if let Some(trash) = files.parent() {
                    let mut info_name = name.to_os_string();
                    info_name.push(".trashinfo");
                    let _ = std::fs::remove_file(trash.join("info").join(info_name));
                }
            }
        }
        Ok(())
    }
}

/// `path` as the shell expects it: backslashes and no verbatim prefix,
/// which Explorer and `ILCreateFromPathW` reject.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn shell_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    let text = match text.strip_prefix(r"\\?\UNC\") {
        Some(rest) => format!(r"\\{rest}"),
        None => text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned(),
    };
    text.replace('/', "\\")
}

/// The `explorer.exe` argument that selects `path`: `/select,"<path>"`,
/// with backslashes and no verbatim prefix, which Explorer rejects.
/// Pass it with `raw_arg`, never `arg`.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn explorer_select_arg(path: &Path) -> String {
    format!("/select,\"{}\"", shell_path(path))
}

/// Reveal, Open, and Recycle Bin Trash staging through the Windows shell.
/// Never `cmd.exe /c start`, which reads shell metacharacters in file names.
#[cfg(windows)]
mod windows {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::time::SystemTime;

    use windows_sys::Win32::UI::Shell::{
        SHFileOperationW, ShellExecuteW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI,
        FOF_SILENT, FO_DELETE, SHFILEOPSTRUCTW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    fn double_nul_wide(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain([0, 0]).collect()
    }

    /// Stage a byte-identical Undo Delete backup under `state_home/Trash` and
    /// send a copy to the Windows Recycle Bin (`SHFileOperationW` with
    /// `FO_DELETE | FOF_ALLOWUNDO`) so both Fotella's `Undo Delete` and
    /// Windows Explorer's Recycle Bin hold the deleted photo.
    pub fn trash(path: &Path, state_home: &Path, now: SystemTime) -> Result<PathBuf, String> {
        // Send a duplicate to the Windows Recycle Bin when interactive shell is available
        let recycle_tmp = state_home.join("recycle-stage");
        if std::fs::create_dir_all(&recycle_tmp).is_ok() {
            if let Some(name) = path.file_name() {
                let dup = recycle_tmp.join(name);
                if std::fs::copy(path, &dup).is_ok() {
                    let from_zz = double_nul_wide(dup.as_os_str());
                    let mut op = SHFILEOPSTRUCTW {
                        hwnd: std::ptr::null_mut(),
                        wFunc: FO_DELETE as u32,
                        pFrom: from_zz.as_ptr(),
                        pTo: std::ptr::null(),
                        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT)
                            as u16,
                        fAnyOperationsAborted: 0,
                        hNameMappings: std::ptr::null_mut(),
                        lpszProgressTitle: std::ptr::null(),
                    };
                    // SAFETY: `from_zz` is double-NUL terminated and outlives `SHFileOperationW`.
                    let rc = unsafe { SHFileOperationW(&mut op) };
                    if rc != 0 && dup.exists() {
                        let _ = std::fs::remove_file(&dup);
                    }
                }
            }
        }
        super::freedesktop::trash(path, state_home, now)
    }

    /// Explorer with the file selected, through the shell API
    /// `SHOpenFolderAndSelectItems`. `explorer /select,` opened the right
    /// folder on Windows Server 2022 but did not select the file, so it is
    /// only the fallback when the shell call fails.
    pub fn reveal(path: &Path) -> Result<(), String> {
        match shell_select(path) {
            Ok(()) => Ok(()),
            Err(why) => {
                eprintln!("SHOpenFolderAndSelectItems failed for {}: {why}", path.display());
                explorer_select(path)
            }
        }
    }

    fn shell_select(path: &Path) -> Result<(), String> {
        use windows_sys::Win32::Foundation::RPC_E_CHANGED_MODE;
        use windows_sys::Win32::System::Com::{
            CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
        };
        use windows_sys::Win32::UI::Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems};

        let file = wide(super::shell_path(path).as_ref());
        // SAFETY: `file` is a NUL-terminated UTF-16 buffer that outlives the
        // calls; the PIDL is freed once with ILFree; CoUninitialize runs only
        // after a successful CoInitializeEx (S_OK or S_FALSE).
        unsafe {
            let hr = CoInitializeEx(
                std::ptr::null(),
                (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
            );
            if hr < 0 && hr != RPC_E_CHANGED_MODE {
                return Err(format!("CoInitializeEx HRESULT 0x{:08X}", hr as u32));
            }
            let pidl = ILCreateFromPathW(file.as_ptr());
            let result = if pidl.is_null() {
                Err("ILCreateFromPathW returned null".to_owned())
            } else {
                let hr = SHOpenFolderAndSelectItems(pidl, 0, std::ptr::null(), 0);
                ILFree(pidl);
                if hr < 0 {
                    Err(format!("HRESULT 0x{:08X}", hr as u32))
                } else {
                    Ok(())
                }
            };
            if hr >= 0 {
                CoUninitialize();
            }
            result
        }
    }

    /// `explorer.exe /select,`. Explorer's exit code is not a result (it
    /// exits 1 on success), so only a failure to start counts.
    fn explorer_select(path: &Path) -> Result<(), String> {
        use std::os::windows::process::CommandExt;
        // raw_arg: Rust's own quoting would wrap the whole `/select,...`
        // argument in quotes, and Explorer then opens Documents instead.
        std::process::Command::new("explorer.exe")
            .raw_arg(super::explorer_select_arg(path))
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("explorer.exe did not start: {e}"))
    }

    /// The shell's default verb for the file.
    pub fn open(path: &Path) -> Result<(), String> {
        let verb = wide("open".as_ref());
        let file = wide(path.as_os_str());
        // SAFETY: both strings are NUL-terminated UTF-16 buffers that live
        // across the call, the parameter, directory and window arguments are
        // null as the function allows, and the call returns a value only.
        let code = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        } as isize;
        // A value above 32 is success (ShellExecuteW documentation).
        if code > 32 {
            Ok(())
        } else {
            Err(format!(
                "the shell could not open {} (code {code})",
                path.display()
            ))
        }
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::{CStr, CString};
    use std::os::unix::ffi::OsStrExt;
    use std::path::{Path, PathBuf};

    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject, Bool};

    /// An NSString's text.
    ///
    /// SAFETY: `s` is null or a live NSString.
    unsafe fn text(s: *mut AnyObject) -> Option<String> {
        let s = s.as_ref()?;
        let c: *const std::ffi::c_char = msg_send![s, UTF8String];
        (!c.is_null()).then(|| CStr::from_ptr(c).to_string_lossy().into_owned())
    }

    /// `-[NSFileManager trashItemAtURL:resultingItemURL:error:]`, which
    /// moves the item to the user's Trash as Finder does.
    pub(super) fn trash(path: &Path) -> Result<PathBuf, String> {
        let c = CString::new(path.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        let string = AnyClass::get(c"NSString").ok_or("NSString class not found")?;
        let url = AnyClass::get(c"NSURL").ok_or("NSURL class not found")?;
        let manager = AnyClass::get(c"NSFileManager").ok_or("NSFileManager class not found")?;
        // SAFETY: each message is a documented Foundation class or instance
        // method, every object pointer is checked for null before use, and
        // the out-parameters are valid pointers to nil-initialised locals.
        unsafe {
            let s: *mut AnyObject = msg_send![string, stringWithUTF8String: c.as_ptr()];
            let s = s.as_ref().ok_or("the path is not valid text")?;
            let u: *mut AnyObject = msg_send![url, fileURLWithPath: s];
            let u = u.as_ref().ok_or("no file URL for the path")?;
            let fm: *mut AnyObject = msg_send![manager, defaultManager];
            let fm = fm.as_ref().ok_or("no file manager")?;
            let mut landed: *mut AnyObject = std::ptr::null_mut();
            let mut error: *mut AnyObject = std::ptr::null_mut();
            let ok: Bool = msg_send![
                fm,
                trashItemAtURL: u,
                resultingItemURL: &mut landed as *mut *mut AnyObject,
                error: &mut error as *mut *mut AnyObject
            ];
            if !ok.as_bool() {
                let why = error.as_ref().and_then(|e| {
                    let d: *mut AnyObject = msg_send![e, localizedDescription];
                    text(d)
                });
                return Err(why.unwrap_or_else(|| "the Trash refused it".into()));
            }
            let landed = landed.as_ref().ok_or("the Trash gave no location")?;
            let p: *mut AnyObject = msg_send![landed, path];
            text(p)
                .map(PathBuf::from)
                .ok_or_else(|| "the Trash gave no path".into())
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A desk that records each call and fails the paths it is told to.
    /// Its trash is a directory, so the gallery's own logic is tested
    /// without the system Trash.
    #[derive(Default)]
    pub struct FakeDesk {
        pub calls: Mutex<Vec<String>>,
        pub fail: Mutex<Vec<PathBuf>>,
        pub bin: Option<PathBuf>,
        pub no_trash: bool,
    }

    impl FakeDesk {
        fn note(&self, what: &str, paths: &[PathBuf]) -> Result<(), String> {
            let names: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
            self.calls
                .lock()
                .unwrap()
                .push(format!("{what} {}", names.join(" ")));
            match paths.iter().find(|p| self.fail.lock().unwrap().contains(p)) {
                Some(p) => Err(format!("refused {}", p.display())),
                None => Ok(()),
            }
        }
    }

    impl Desk for FakeDesk {
        fn reveal(&self, paths: &[PathBuf]) -> Result<(), String> {
            self.note("reveal", paths)
        }
        fn open(&self, paths: &[PathBuf]) -> Result<(), String> {
            self.note("open", paths)
        }
        fn email(&self, files: &[PathBuf]) -> Result<MailHandoff, String> {
            self.note("email", files).map(|()| MailHandoff::Composed)
        }
        fn set_wallpaper(&self, file: &Path) -> Result<(), String> {
            self.note("wallpaper", &[file.to_path_buf()])
        }
        fn can_trash(&self) -> bool {
            !self.no_trash
        }
        fn trash(&self, path: &Path) -> Result<PathBuf, String> {
            self.note("trash", &[path.to_path_buf()])?;
            let bin = self.bin.as_ref().ok_or("no bin")?;
            let to = bin.join(path.file_name().ok_or("no name")?);
            std::fs::rename(path, &to).map_err(|e| e.to_string())?;
            Ok(to)
        }
    }

    /// The hand-off command lines: macOS makes a Mail.app message with the
    /// paths as argv (a quote in a name stays out of the script text), then
    /// falls back to `open -a Mail`; Linux runs `xdg-email --attach` per file.
    #[test]
    fn the_mail_hand_off_runs_the_right_commands() {
        use std::cell::RefCell;
        use std::ffi::OsStr;
        let files = vec![
            PathBuf::from("/tmp/a \"b\".jpg"),
            PathBuf::from("/tmp/c.jpg"),
        ];
        let seen: RefCell<Vec<(String, Vec<String>)>> = RefCell::new(Vec::new());
        let fail_first = RefCell::new(true);
        let run = |prog: &str, args: &[&OsStr]| -> Result<(), String> {
            seen.borrow_mut().push((
                prog.to_owned(),
                args.iter()
                    .map(|a| a.to_string_lossy().into_owned())
                    .collect(),
            ));
            if prog.ends_with("osascript") && *fail_first.borrow() {
                Err("no Mail".into())
            } else {
                Ok(())
            }
        };
        assert_eq!(linux_mail(&files, &run), Ok(MailHandoff::Composed));
        {
            let s = seen.borrow();
            assert_eq!(s[0].0, "xdg-email");
            assert_eq!(
                s[0].1,
                ["--attach", "/tmp/a \"b\".jpg", "--attach", "/tmp/c.jpg"]
            );
        }
        seen.borrow_mut().clear();
        *fail_first.borrow_mut() = false;
        assert_eq!(mac_mail(&files, &run), Ok(MailHandoff::Composed));
        {
            let s = seen.borrow();
            assert_eq!(s.len(), 1);
            assert_eq!(s[0].0, "/usr/bin/osascript");
            let a = &s[0].1;
            assert!(a.ends_with(&["/tmp/a \"b\".jpg".to_string(), "/tmp/c.jpg".to_string()]));
            assert!(
                !a.iter().take(a.len() - 2).any(|l| l.contains("/tmp/")),
                "paths stay out of the script text"
            );
            assert!(a.iter().any(|l| l.contains("make new outgoing message")));
        }
        seen.borrow_mut().clear();
        *fail_first.borrow_mut() = true;
        assert_eq!(mac_mail(&files, &run), Ok(MailHandoff::Composed));
        let s = seen.borrow();
        assert_eq!(s.len(), 2, "osascript failed, so open -a Mail ran");
        assert_eq!(s[1].0, "/usr/bin/open");
        assert_eq!(s[1].1[..2], ["-a", "Mail"]);
    }

    /// E16: Set as Desktop runs the right commands. macOS passes the path as
    /// argv after the script lines, so a quote in the path stays out of the
    /// script text. Linux sets both GNOME keys to a percent-encoded file URI.
    /// The real wallpaper is never touched here.
    #[test]
    fn the_wallpaper_hand_off_runs_the_right_commands() {
        use std::cell::RefCell;
        use std::ffi::OsStr;
        let file = PathBuf::from("/tmp/my \"pics\"/fotella-desktop-1.jpg");
        let seen: RefCell<Vec<(String, Vec<String>)>> = RefCell::new(Vec::new());
        let run = |prog: &str, args: &[&OsStr]| -> Result<(), String> {
            seen.borrow_mut().push((
                prog.to_owned(),
                args.iter()
                    .map(|a| a.to_string_lossy().into_owned())
                    .collect(),
            ));
            Ok(())
        };
        mac_wallpaper(&file, &run).unwrap();
        {
            let s = seen.borrow();
            assert_eq!(s.len(), 1);
            assert_eq!(s[0].0, "/usr/bin/osascript");
            let a = &s[0].1;
            assert_eq!(a.last().unwrap(), "/tmp/my \"pics\"/fotella-desktop-1.jpg");
            let script = &a[..a.len() - 1];
            assert!(
                !script
                    .iter()
                    .any(|l| l.contains("/tmp/") || l.contains("pics")),
                "the path stays out of the script text: {script:?}"
            );
            assert!(script
                .iter()
                .any(|l| l.contains("tell every desktop to set picture to POSIX file")));
            assert!(script.iter().any(|l| l.contains("on run argv")));
        }
        seen.borrow_mut().clear();
        linux_wallpaper(&file, &run).unwrap();
        let s = seen.borrow();
        assert_eq!(s.len(), 2);
        for (call, key) in s.iter().zip(["picture-uri", "picture-uri-dark"]) {
            assert_eq!(call.0, "gsettings");
            assert_eq!(call.1[..3], ["set", "org.gnome.desktop.background", key]);
            assert_eq!(call.1[3], file_uri(&file));
            assert!(
                call.1[3].starts_with("file:///tmp/my%20%22pics%22/"),
                "{}",
                call.1[3]
            );
        }
        // A failing first key stops the second.
        let fail = |_: &str, _: &[&OsStr]| -> Result<(), String> { Err("no schema".into()) };
        assert_eq!(linux_wallpaper(&file, &fail), Err("no schema".into()));
    }

    /// A fresh directory under the workspace's `target/`, removed first if a
    /// previous run left it.
    pub fn scratch(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-scratch")
            .join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// C5: the real desk moves a file into the system Trash, not an unlink:
    /// the file leaves its folder and exists at the Trash path the system
    /// reports, then `restore` puts it back at its original path. The file
    /// lives in the workspace's `target/`, and is restored before the test
    /// ends whatever the assertions find.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_system_desk_trashes_into_the_trash_and_restores() {
        let dir = scratch("system-trash");
        let file = dir.join(format!("fotella-trash-test-{}.txt", std::process::id()));
        std::fs::write(&file, b"fotella").unwrap();
        let landed = SystemDesk.trash(&file).expect("the Trash takes it");
        let gone = !file.exists();
        let there = std::fs::read(&landed).ok();
        let restored = SystemDesk.restore(&landed, &file);
        assert!(restored.is_ok(), "restore: {restored:?}");
        assert!(gone, "the file left its folder");
        assert_eq!(
            there.as_deref(),
            Some(&b"fotella"[..]),
            "the bytes are in the Trash"
        );
        // The home volume uses `.Trash`; other volumes use `.Trashes/<uid>`.
        assert!(
            landed
                .components()
                .any(|c| c.as_os_str() == ".Trash" || c.as_os_str() == ".Trashes"),
            "{} is in a .Trash or .Trashes",
            landed.display()
        );
        assert_eq!(
            std::fs::read(&file).unwrap(),
            b"fotella",
            "back at its path"
        );
        assert!(!landed.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// WI-18: the journal's records read back, and a settled record leaves
    /// the pending undo while the rest of its batch stays.
    #[test]
    fn trash_journal_records_round_trip_and_settle() {
        let dir = scratch("trash-journal-records");
        let path = dir.join(TRASH_UNDO_JOURNAL);
        let rec = |n: u64| TrashRecord {
            original: dir.join(format!("p{n}.jpg")),
            trashed: dir.join(format!("bin/p{n}.jpg")),
            deleted_at: 1_700_000_000 + n,
            size: 10 * n,
            mtime: 5 * n,
        };
        {
            let (mut j, pending, note) = TrashJournal::open(&path).unwrap();
            assert!(pending.is_empty() && note.is_none());
            j.trashed(&[rec(1), rec(2)]).unwrap();
            j.trashed(&[rec(3)]).unwrap();
            j.settled(&rec(2)).unwrap();
        }
        let (mut j, pending, _) = TrashJournal::open(&path).unwrap();
        assert_eq!(pending, vec![vec![rec(1)], vec![rec(3)]]);
        assert!(
            TrashJournal::open(&path).is_err(),
            "a second handle is refused while one is open"
        );
        j.settled(&rec(1)).unwrap();
        drop(j);
        let (_, pending, _) = TrashJournal::open(&path).unwrap();
        assert_eq!(pending, vec![vec![rec(3)]]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// WI-18 Linux half, cfg-free: the freedesktop Trash takes the photo into
    /// `files/` beside a valid `info/*.trashinfo`, a second photo of the same
    /// name gets its own entry, and restore puts it back and removes the info.
    #[test]
    fn freedesktop_trash_roundtrip_writes_valid_trashinfo() {
        let dir = scratch("freedesktop-trash");
        let home = dir.join("data");
        let photo = dir.join("a photo%.jpg");
        std::fs::write(&photo, b"bytes").unwrap();
        // 2023-11-14T22:13:20 UTC.
        let when = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        let landed = freedesktop::trash(&photo, &home, when).unwrap();
        assert_eq!(landed, home.join("Trash/files/a photo%.jpg"));
        assert!(!photo.exists());
        let info = std::fs::read_to_string(home.join("Trash/info/a photo%.jpg.trashinfo")).unwrap();
        let abs = std::path::absolute(&photo).unwrap();
        let want_path = percent_path(&path_bytes(&abs));
        assert_eq!(
            info,
            format!("[Trash Info]\nPath={want_path}\nDeletionDate=2023-11-14T22:13:20\n")
        );
        assert!(want_path.contains("a%20photo%25.jpg"), "{want_path}");

        std::fs::write(&photo, b"second").unwrap();
        let second = freedesktop::trash(&photo, &home, when).unwrap();
        assert_eq!(second, home.join("Trash/files/a photo%.jpg 2"));
        assert!(home.join("Trash/info/a photo%.jpg 2.trashinfo").exists());

        freedesktop::restore(&landed, &photo).unwrap();
        assert_eq!(std::fs::read(&photo).unwrap(), b"bytes");
        assert!(!home.join("Trash/info/a photo%.jpg.trashinfo").exists());
        assert!(
            freedesktop::restore(&second, &photo).is_err(),
            "never over a file"
        );
        assert!(second.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn deletion_dates_are_civil_utc() {
        let at = |s| std::time::UNIX_EPOCH + std::time::Duration::from_secs(s);
        assert_eq!(freedesktop::deletion_date(at(0)), "1970-01-01T00:00:00");
        assert_eq!(
            freedesktop::deletion_date(at(951_782_400)),
            "2000-02-29T00:00:00"
        );
        assert_eq!(
            freedesktop::deletion_date(at(4_102_444_799)),
            "2099-12-31T23:59:59"
        );
    }

    /// WI-18 Linux half on the host: the system desk trashes into the user's
    /// home Trash with a valid `.trashinfo` and restores. Runs on `plex`.
    #[cfg(target_os = "linux")]
    #[test]
    fn linux_trash_roundtrip_writes_valid_trashinfo() {
        let dir = scratch("linux-system-trash");
        let file = dir.join(format!("fotella-trash-test-{}.txt", std::process::id()));
        std::fs::write(&file, b"fotella").unwrap();
        let landed = SystemDesk.trash(&file).expect("the Trash takes it");
        let name = landed.file_name().unwrap().to_os_string();
        let mut info_name = name.clone();
        info_name.push(".trashinfo");
        let info = landed
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("info")
            .join(info_name);
        let text = std::fs::read_to_string(&info).unwrap_or_default();
        let restored = SystemDesk.restore(&landed, &file);
        assert!(restored.is_ok(), "restore: {restored:?}");
        assert!(text.starts_with("[Trash Info]\nPath=/"), "{text}");
        assert!(text.contains("\nDeletionDate="), "{text}");
        assert!(!info.exists(), "restore removes the trashinfo");
        assert_eq!(std::fs::read(&file).unwrap(), b"fotella");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// WI-18 macOS half, the plan's name for the system round trip.
    #[cfg(target_os = "macos")]
    #[test]
    fn macos_trash_roundtrip() {
        // On the boot volume, so the photo goes to the user's own `~/.Trash`
        // and not a `.Trashes/<uid>` of the scratch volume.
        let dir = std::env::temp_dir().join(format!("fotella-macos-trash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(format!("fotella-roundtrip-{}.txt", std::process::id()));
        std::fs::write(&file, b"roundtrip").unwrap();
        let landed = SystemDesk.trash(&file).expect("the Trash takes it");
        let restored = SystemDesk.restore(&landed, &file);
        assert!(restored.is_ok(), "restore: {restored:?}");
        assert!(!landed.exists());
        assert!(
            landed.components().any(|c| c.as_os_str() == ".Trash"),
            "{} is in the home .Trash",
            landed.display()
        );
        assert_eq!(std::fs::read(&file).unwrap(), b"roundtrip");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// WI-18 Linux Reveal: D-Bus first, the folder through `xdg-open` when
    /// no file manager answers.
    #[test]
    fn freedesktop_reveal_falls_back_to_the_folder() {
        let calls = Mutex::new(Vec::new());
        let bus_up = std::sync::atomic::AtomicBool::new(true);
        let runner = |program: &str, args: &[&std::ffi::OsStr]| -> Result<(), String> {
            let line: Vec<String> = args
                .iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect();
            calls
                .lock()
                .unwrap()
                .push(format!("{program} {}", line.join(" ")));
            if program == "gdbus" && !bus_up.load(std::sync::atomic::Ordering::Relaxed) {
                Err("no file manager".into())
            } else {
                Ok(())
            }
        };
        let photo = PathBuf::from("/home/j/a b.jpg");
        freedesktop_reveal(std::slice::from_ref(&photo), &runner).unwrap();
        let got = std::mem::take(&mut *calls.lock().unwrap());
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(
            got[0].contains("ShowItems ['file:///home/j/a%20b.jpg']"),
            "{got:?}"
        );
        bus_up.store(false, std::sync::atomic::Ordering::Relaxed);
        freedesktop_reveal(&[photo], &runner).unwrap();
        let got = std::mem::take(&mut *calls.lock().unwrap());
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!(got[1], "xdg-open /home/j");
    }

    #[test]
    fn file_uris_percent_encode_the_path() {
        assert_eq!(
            file_uri(Path::new("/home/j/a b#.jpg")),
            "file:///home/j/a%20b%23.jpg"
        );
    }

    /// C7: a launch that fails reports why instead of returning success.
    #[test]
    fn a_failed_launch_reports_its_error() {
        let r = run("/nonexistent/fotella-no-such-program", &[]);
        assert!(
            r.as_ref().is_err_and(|e| e.contains("did not start")),
            "{r:?}"
        );
        // A program that starts and exits non-zero with nothing on stderr.
        let r = if cfg!(windows) {
            run("cmd", &["/c".as_ref(), "exit 1".as_ref()])
        } else {
            run("/usr/bin/false", &[])
        };
        assert!(
            r.as_ref().is_err_and(|e| e.contains("exited with")),
            "{r:?}"
        );
    }

    #[test]
    fn restore_moves_the_file_without_changing_its_bytes() {
        let dir = scratch("restore-no-replace-success");
        let from = dir.join("trashed.bin");
        let to = dir.join("original.bin");
        std::fs::write(&from, b"trashed photo bytes").unwrap();

        SystemDesk.restore(&from, &to).unwrap();

        assert!(!from.exists());
        assert_eq!(std::fs::read(&to).unwrap(), b"trashed photo bytes");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn restore_rejects_a_destination_created_at_the_move_boundary() {
        let dir = scratch("restore-no-replace-collision");
        let from = dir.join("trashed.bin");
        let to = dir.join("original.bin");
        std::fs::write(&from, b"trashed photo bytes").unwrap();

        let result =
            restore_no_replace_with(&from, &to, || std::fs::write(&to, b"new destination bytes"));

        assert!(
            result.is_err(),
            "restore must fail on the atomic rename collision"
        );
        assert_eq!(std::fs::read(&from).unwrap(), b"trashed photo bytes");
        assert_eq!(std::fs::read(&to).unwrap(), b"new destination bytes");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn explorer_select_arg_quotes_spaces_and_strips_the_verbatim_prefix() {
        let plain = explorer_select_arg(Path::new(r"C:\Users\Jo Bloggs\Pictures\a b.jpg"));
        assert_eq!(plain, r#"/select,"C:\Users\Jo Bloggs\Pictures\a b.jpg""#);
        let verbatim = explorer_select_arg(Path::new(r"\\?\C:\My Photos\x.jpg"));
        assert_eq!(verbatim, r#"/select,"C:\My Photos\x.jpg""#);
        let unc = explorer_select_arg(Path::new(r"\\?\UNC\nas\share\x y.jpg"));
        assert_eq!(unc, r#"/select,"\\nas\share\x y.jpg""#);
        let fwd = explorer_select_arg(Path::new("C:/My Photos/x.jpg"));
        assert_eq!(fwd, r#"/select,"C:\My Photos\x.jpg""#);
    }
}
