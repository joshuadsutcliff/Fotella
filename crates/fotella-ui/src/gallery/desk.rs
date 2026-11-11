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
    /// Whether [`Desk::trash`] works on this system.
    fn can_trash(&self) -> bool;
    /// Move `path` to the system Trash; the path it now has there.
    fn trash(&self, path: &Path) -> Result<PathBuf, String>;
    /// Move a trashed file at `from` back to `to`, never over a file there.
    fn restore(&self, from: &Path, to: &Path) -> Result<(), String> {
        restore_no_replace(from, to)
    }
}

/// The real desktop: Finder and the default applications through `open`,
/// and NSFileManager's trash on macOS; `xdg-open` elsewhere, with no trash.
pub(super) struct SystemDesk;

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
    fn reveal(&self, paths: &[PathBuf]) -> Result<(), String> {
        if cfg!(target_os = "macos") {
            let mut args: Vec<&std::ffi::OsStr> = vec!["-R".as_ref()];
            args.extend(paths.iter().map(|p| p.as_os_str()));
            run("/usr/bin/open", &args)
        } else {
            // xdg-open has no select-the-file form: open the folder it is in.
            for p in paths {
                let dir = p.parent().unwrap_or(p);
                run("xdg-open", &[dir.as_os_str()])?;
            }
            Ok(())
        }
    }

    fn open(&self, paths: &[PathBuf]) -> Result<(), String> {
        if cfg!(target_os = "macos") {
            let args: Vec<&std::ffi::OsStr> = paths.iter().map(|p| p.as_os_str()).collect();
            run("/usr/bin/open", &args)
        } else {
            paths
                .iter()
                .try_for_each(|p| run("xdg-open", &[p.as_os_str()]))
        }
    }

    fn can_trash(&self) -> bool {
        cfg!(target_os = "macos")
    }

    #[cfg(target_os = "macos")]
    fn trash(&self, path: &Path) -> Result<PathBuf, String> {
        macos::trash(path)
    }

    #[cfg(not(target_os = "macos"))]
    fn trash(&self, _path: &Path) -> Result<PathBuf, String> {
        Err("moving to the Trash is supported on macOS only in this build".into())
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
}
