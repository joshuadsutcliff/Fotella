//! The shared append-only journal: framing, check, torn-versus-corrupt
//! classification, quarantine-never-truncate and `.torn-` preservation, in one
//! type that is generic over the record payload.
//!
//! File layout: an 8 byte header (a 7 byte magic and a version byte), then
//! frames. A frame is a `u32` LE length, the payload, and a 16 byte check, the
//! first 16 bytes of BLAKE3 over the length bytes followed by the payload.
//!
//! A frame is torn only when the file ends before the length its header gives.
//! That frame never happened: its bytes are copied to `<name>.torn-<seconds>`,
//! then the file is cut once, before the first append of a session. A frame
//! that fits in the file and fails its check, or a frame header shorter than
//! four bytes, is corruption: the file is renamed to
//! `<name>.corrupt-<seconds>` (never deleted, never truncated) and a fresh
//! journal takes its place. Anything else that does not read is a refusal and
//! the file is left alone.
//!
//! One writer at a time. [`Journal::open_for_append`] takes an exclusive
//! advisory lock on `<journal>.lock` before it reads a byte, and holds it for
//! the life of the handle. A second opener gets [`JournalError::Busy`] and
//! changes nothing, so a live writer's half-written tail is never mistaken for
//! a torn one and never cut.

use std::fmt;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::durable::{flush_file, sync_dir};
use crate::rename_no_replace;

/// The default 7 byte magic, the one the output journal carries.
pub const JOURNAL_MAGIC: [u8; 7] = *b"FOTOUTJ";
/// The only version this build reads or writes. An unknown version is a hard
/// error.
pub const JOURNAL_VERSION: u8 = 1;
/// Magic plus the version byte.
pub const HEADER_LEN: usize = 8;
/// The longest payload a frame may carry.
pub const MAX_RECORD: usize = 1 << 20;
/// Bytes in a frame's check.
pub const CHECK_LEN: usize = 16;

/// A record payload a [`Journal`] can carry.
pub trait JournalRecord: Sized {
    /// Names the journal in messages, for example `output journal`.
    const LABEL: &'static str;
    /// The 7 byte magic at the head of the file.
    const MAGIC: [u8; 7] = JOURNAL_MAGIC;
    /// The payload bytes of this record.
    fn encode(&self) -> Vec<u8>;
    /// The record of one payload, or `None` when it does not read.
    fn decode(payload: &[u8]) -> Option<Self>;
}

/// What made a journal corrupt rather than torn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CorruptKind {
    /// A frame whose length fits in the file failed its check.
    ChecksumMismatch,
    /// Fewer than four bytes follow the last whole frame, so no length can be
    /// read.
    ShortHeader,
}

/// A journal that is damaged, not torn. `at` is the byte offset of the frame
/// that does not read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JournalCorrupt {
    pub at: u64,
    pub kind: CorruptKind,
}

/// A journal's bytes, read.
#[derive(Debug, PartialEq, Eq)]
pub enum Parsed<R> {
    /// Every frame checks. `valid_len` ends the last whole frame, and
    /// anything after it is a torn append.
    Clean { records: Vec<R>, valid_len: u64 },
    /// A frame fails its check, or a frame header is short. `records` holds
    /// every frame that still checks, before and after the bad one.
    Corrupt {
        records: Vec<R>,
        corrupt: JournalCorrupt,
    },
}

/// Another handle holds the journal's lock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalBusy {
    /// The lock file that is held.
    pub lock_path: PathBuf,
}

impl fmt::Display for JournalBusy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "another writer holds {}; the journal was left as it is",
            self.lock_path.display()
        )
    }
}

/// Why a journal did not open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JournalError {
    /// A second opener. Nothing was read, renamed or truncated.
    Busy(JournalBusy),
    /// The journal cannot be used. The file is left as it was found.
    Refused(String),
}

impl fmt::Display for JournalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            JournalError::Busy(busy) => busy.fmt(f),
            JournalError::Refused(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for JournalError {}

/// A corrupt journal that was set aside on open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Salvaged {
    pub corrupt: JournalCorrupt,
    /// Where the corrupt journal now is. It is never deleted.
    pub preserved: PathBuf,
}

/// An open journal, its records and, when the file was corrupt, where it went.
pub struct Opened<R> {
    pub journal: Journal<R>,
    /// Every record that still checks.
    pub records: Vec<R>,
    pub corrupt: Option<Salvaged>,
}

/// How a test makes an append fail.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppendFault {
    /// Half the frame reaches the file, then the write fails.
    ShortWrite,
    /// The whole frame reaches the file, then the sync fails.
    SyncFails,
    /// A short write whose repair fails too.
    RepairFails,
}

/// An append that did not land.
#[derive(Debug)]
pub struct AppendFailure {
    pub error: io::Error,
    /// The file could not go back to its valid length.
    pub unrepaired: Option<io::Error>,
}

/// Frame an encoded payload: length, payload, check.
pub fn frame_record(payload: &[u8]) -> Vec<u8> {
    let len_bytes = (payload.len() as u32).to_le_bytes();
    let mut hasher = blake3::Hasher::new();
    hasher.update(&len_bytes);
    hasher.update(payload);
    let check = hasher.finalize();
    let mut out = Vec::with_capacity(4 + payload.len() + CHECK_LEN);
    out.extend_from_slice(&len_bytes);
    out.extend_from_slice(payload);
    out.extend_from_slice(&check.as_bytes()[..CHECK_LEN]);
    out
}

/// The length field of the frame at the start of `rest`, if four bytes are
/// there.
fn frame_len_field(rest: &[u8]) -> Option<usize> {
    let field: [u8; 4] = rest.get(..4)?.try_into().ok()?;
    Some(u32::from_le_bytes(field) as usize)
}

/// Whether `frame` is a whole frame whose check holds.
fn frame_checks(frame: &[u8], len: usize) -> bool {
    frame_record(&frame[4..4 + len]) == frame
}

/// The frames after a corrupt one that still check. Stops at the first frame
/// that does not, since its length cannot be trusted to find the next.
fn salvage_after<R: JournalRecord>(bytes: &[u8], mut at: usize, records: &mut Vec<R>) {
    while let Some(len) = bytes.get(at..).and_then(frame_len_field) {
        if len > MAX_RECORD {
            return;
        }
        let frame_len = 4 + len + CHECK_LEN;
        let Some(frame) = bytes.get(at..at + frame_len) else {
            return;
        };
        if !frame_checks(frame, len) {
            return;
        }
        let Some(record) = R::decode(&frame[4..4 + len]) else {
            return;
        };
        records.push(record);
        at += frame_len;
    }
}

/// The records of a journal's bytes. A frame is torn only when the file ends
/// before the length its header gives. A frame that fits and does not check
/// is corrupt, last or not.
pub fn parse_journal<R: JournalRecord>(bytes: &[u8]) -> Result<Parsed<R>, String> {
    let label = R::LABEL;
    if bytes.len() < HEADER_LEN {
        // A torn creation. Only a prefix of the header can be here.
        let mut full = R::MAGIC.to_vec();
        full.push(JOURNAL_VERSION);
        if !full.starts_with(bytes) {
            return Err(format!("the {label} has a bad header"));
        }
        return Ok(Parsed::Clean {
            records: Vec::new(),
            valid_len: 0,
        });
    }
    if bytes[..7] != R::MAGIC {
        return Err(format!("this file is not an {label}"));
    }
    if bytes[7] != JOURNAL_VERSION {
        return Err(format!(
            "the {label} has version {}, this build reads {JOURNAL_VERSION}",
            bytes[7]
        ));
    }
    let mut at = HEADER_LEN;
    let mut records = Vec::new();
    while at < bytes.len() {
        let rest = &bytes[at..];
        let Some(len) = frame_len_field(rest) else {
            return Ok(Parsed::Corrupt {
                records,
                corrupt: JournalCorrupt {
                    at: at as u64,
                    kind: CorruptKind::ShortHeader,
                },
            });
        };
        if len > MAX_RECORD {
            return Err(format!("the {label} is corrupt at byte {at}"));
        }
        let frame_len = 4 + len + CHECK_LEN;
        if rest.len() < frame_len {
            break; // Torn body.
        }
        let frame = &rest[..frame_len];
        if !frame_checks(frame, len) {
            salvage_after(bytes, at + frame_len, &mut records);
            return Ok(Parsed::Corrupt {
                records,
                corrupt: JournalCorrupt {
                    at: at as u64,
                    kind: CorruptKind::ChecksumMismatch,
                },
            });
        }
        let record = R::decode(&frame[4..4 + len])
            .ok_or_else(|| format!("the {label} has a bad record at byte {at}"))?;
        records.push(record);
        at += frame_len;
    }
    Ok(Parsed::Clean {
        records,
        valid_len: at as u64,
    })
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// `<file name>.<tag>-<unix seconds>` beside `path`, with a counter when that
/// name is taken, so nothing already kept is replaced.
fn kept_path(path: &Path, tag: &str) -> PathBuf {
    let name = path.file_name().map_or_else(
        || "journal".to_owned(),
        |n| n.to_string_lossy().into_owned(),
    );
    let stem = format!("{name}.{tag}-{}", now_secs());
    let mut candidate = path.with_file_name(&stem);
    let mut n = 1u32;
    while candidate.symlink_metadata().is_ok() {
        candidate = path.with_file_name(format!("{stem}-{n}"));
        n += 1;
    }
    candidate
}

/// Sync the directory that holds `path`, when it has one.
fn sync_parent(path: &Path) -> io::Result<()> {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => sync_dir(parent),
        _ => Ok(()),
    }
}

/// Copy the bytes after `from` to a new `.torn-<seconds>` file and sync it,
/// so a truncation never drops bytes that no one can read again. A length
/// field with a flipped bit looks the same as a torn append, and this copy is
/// what keeps that case recoverable.
fn keep_torn_tail(path: &Path, from: u64) -> io::Result<PathBuf> {
    let bytes = fs::read(path)?;
    let tail = bytes.get(from as usize..).unwrap_or_default();
    let kept = kept_path(path, "torn");
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&kept)?;
    file.write_all(tail)?;
    flush_file(&file)?;
    sync_parent(path)?;
    Ok(kept)
}

/// Cut the file to `len` and sync. This takes its own handle because an append
/// handle on Windows has no `FILE_WRITE_DATA`, so `SetEndOfFile` on it is
/// denied. An append handle already open still lands at the new end.
fn truncate_to(path: &Path, len: u64) -> io::Result<()> {
    let file = OpenOptions::new().write(true).open(path)?;
    file.set_len(len)?;
    flush_file(&file)
}

/// Whether `e` says the file system does not support the advisory lock.
fn is_unsupported(e: &io::Error) -> bool {
    if e.kind() == io::ErrorKind::Unsupported {
        return true;
    }
    let code = e.raw_os_error();
    // ENOTSUP and EOPNOTSUPP: 45 and 102 on macOS, both 95 on Linux.
    // On Windows: ERROR_NOT_SUPPORTED (50) and ERROR_INVALID_FUNCTION (1).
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

/// `<journal>.lock`, beside the journal.
fn lock_path_of(path: &Path) -> PathBuf {
    let name = path.file_name().map_or_else(
        || "journal".to_owned(),
        |n| n.to_string_lossy().into_owned(),
    );
    path.with_file_name(format!("{name}.lock"))
}

/// Take the exclusive lock without waiting. A held lock is
/// [`JournalError::Busy`]. A file system with no advisory locks refuses: a
/// journal that cannot be guarded does not open (it fails closed, as the
/// instance guard does).
fn take_lock(path: &Path, label: &str) -> Result<File, JournalError> {
    let lock_path = lock_path_of(path);
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| JournalError::Refused(format!("cannot open {}: {e}", lock_path.display())))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(JournalError::Busy(JournalBusy { lock_path })),
        Err(TryLockError::Error(e)) if is_unsupported(&e) => Err(JournalError::Refused(format!(
            "the {label} cannot be guarded: {} does not support file locks",
            lock_path.display()
        ))),
        Err(TryLockError::Error(e)) => Err(JournalError::Refused(format!(
            "cannot lock {}: {e}",
            lock_path.display()
        ))),
    }
}

/// An append handle over one journal file.
pub struct Journal<R> {
    path: PathBuf,
    file: Option<File>,
    valid_len: u64,
    /// Held for the life of the handle. The lock goes when this drops.
    _lock: File,
    _record: PhantomData<fn(&R)>,
}

impl<R: JournalRecord> Journal<R> {
    /// Lock `<path>.lock`, then read the journal. The lock comes first, so a
    /// second opener reads, renames and truncates nothing.
    ///
    /// A corrupt journal is renamed to `<name>.corrupt-<seconds>`, never
    /// deleted or truncated, and a fresh journal takes its place. The records
    /// that still check come back with the [`Salvaged`] note. If the rename
    /// fails, the journal is refused and left as it is. A torn tail is cut
    /// later, once, before the first append.
    pub fn open_for_append(path: &Path) -> Result<Opened<R>, JournalError> {
        let lock = take_lock(path, R::LABEL)?;
        let parsed = match fs::read(path) {
            Ok(bytes) => parse_journal::<R>(&bytes).map_err(JournalError::Refused)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Parsed::Clean {
                records: Vec::new(),
                valid_len: 0,
            },
            Err(e) => {
                return Err(JournalError::Refused(format!(
                    "cannot read {}: {e}",
                    path.display()
                )))
            }
        };
        let (records, valid_len, corrupt) = match parsed {
            Parsed::Clean { records, valid_len } => (records, valid_len, None),
            Parsed::Corrupt { records, corrupt } => {
                let preserved = kept_path(path, "corrupt");
                rename_no_replace(path, &preserved)
                    .and_then(|()| sync_parent(path))
                    .map_err(|e| {
                        JournalError::Refused(format!(
                            "the {} is corrupt at byte {} and could not be set aside: {e}",
                            R::LABEL,
                            corrupt.at
                        ))
                    })?;
                (records, 0, Some(Salvaged { corrupt, preserved }))
            }
        };
        Ok(Opened {
            journal: Journal {
                path: path.to_path_buf(),
                file: None,
                valid_len,
                _lock: lock,
                _record: PhantomData,
            },
            records,
            corrupt,
        })
    }

    /// The journal file's path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Open the file for append. The first call cuts a torn tail found at
    /// open, after copying the dropped bytes out, and writes the header of a
    /// new journal.
    pub fn prepare(&mut self) -> io::Result<()> {
        if self.file.is_some() {
            return Ok(());
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        let on_disk = file.metadata()?.len();
        // The one truncation: a torn tail found at open, before the first
        // append of this session. The dropped bytes are copied out first.
        if on_disk > self.valid_len {
            keep_torn_tail(&self.path, self.valid_len)?;
            truncate_to(&self.path, self.valid_len)?;
        }
        if self.valid_len == 0 {
            let mut header = R::MAGIC.to_vec();
            header.push(JOURNAL_VERSION);
            file.write_all(&header)?;
            flush_file(&file)?;
            sync_parent(&self.path)?;
            self.valid_len = HEADER_LEN as u64;
        }
        self.file = Some(file);
        Ok(())
    }

    /// One `write` and one sync. On failure the record counts as not written
    /// and the file goes back to its valid length, because a later record
    /// after leftover bytes would make the whole journal unreadable.
    pub fn append(&mut self, record: &R, fault: Option<AppendFault>) -> Result<(), AppendFailure> {
        let frame = frame_record(&record.encode());
        // The first append writes the header, so the valid length is read after.
        self.prepare().map_err(|e| AppendFailure {
            error: e,
            unrepaired: None,
        })?;
        let valid_len = self.valid_len;
        let file = self.file.as_mut().expect("prepare opened the handle");
        let injected = || io::Error::other("injected journal fault");
        let written = match fault {
            Some(AppendFault::ShortWrite | AppendFault::RepairFails) => file
                .write_all(&frame[..frame.len() / 2])
                .and_then(|()| Err(injected())),
            Some(AppendFault::SyncFails) => file.write_all(&frame).and_then(|()| Err(injected())),
            None => file.write_all(&frame).and_then(|()| flush_file(file)),
        };
        if let Err(error) = written {
            let repaired = if fault == Some(AppendFault::RepairFails) {
                Err(injected())
            } else {
                truncate_to(&self.path, valid_len)
            };
            return Err(AppendFailure {
                error,
                unrepaired: repaired.err(),
            });
        }
        self.valid_len += frame.len() as u64;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A tiny payload: one tag byte and a `u32`.
    #[derive(Clone, Debug, PartialEq, Eq)]
    struct Rec(u32);

    impl JournalRecord for Rec {
        const LABEL: &'static str = "test journal";
        fn encode(&self) -> Vec<u8> {
            let mut out = vec![9];
            out.extend_from_slice(&self.0.to_le_bytes());
            out
        }
        fn decode(payload: &[u8]) -> Option<Self> {
            match payload {
                [9, a, b, c, d] => Some(Rec(u32::from_le_bytes([*a, *b, *c, *d]))),
                _ => None,
            }
        }
    }

    fn tempdir(name: &str) -> PathBuf {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "fotella-core-journal-{name}-{n}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn journal_of(records: &[Rec]) -> (Vec<u8>, Vec<usize>) {
        let mut bytes = JOURNAL_MAGIC.to_vec();
        bytes.push(JOURNAL_VERSION);
        let mut starts = Vec::new();
        for r in records {
            starts.push(bytes.len());
            bytes.extend_from_slice(&frame_record(&r.encode()));
        }
        (bytes, starts)
    }

    fn kept(dir: &Path, tag: &str) -> Vec<PathBuf> {
        let mut found: Vec<PathBuf> = fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.file_name()
                    .is_some_and(|n| n.to_string_lossy().contains(&format!(".{tag}-")))
            })
            .collect();
        found.sort();
        found
    }

    #[test]
    fn two_writers_second_open_is_journal_busy_and_truncates_nothing() {
        let dir = tempdir("two-writers");
        let path = dir.join("j.fojl");
        // A torn tail that the first handle has not cut yet. A second opener
        // that read it as torn would cut it, or copy it to a `.torn-` file.
        let (good, _) = journal_of(&[Rec(1)]);
        let mut bytes = good.clone();
        bytes.extend_from_slice(&[200, 0, 0, 0, 5]);
        fs::write(&path, &bytes).unwrap();

        let mut first = Journal::<Rec>::open_for_append(&path).unwrap().journal;
        let before = fs::read(&path).unwrap();
        match Journal::<Rec>::open_for_append(&path) {
            Err(JournalError::Busy(busy)) => {
                assert_eq!(busy.lock_path, dir.join("j.fojl.lock"));
            }
            Err(other) => panic!("expected Busy, got {other:?}"),
            Ok(_) => panic!("a second writer opened"),
        }
        assert_eq!(
            fs::read(&path).unwrap(),
            before,
            "the second open changed nothing"
        );
        assert!(kept(&dir, "torn").is_empty());
        assert!(kept(&dir, "corrupt").is_empty());

        // The first handle's later appends survive.
        first.append(&Rec(2), None).ok().unwrap();
        first.append(&Rec(3), None).ok().unwrap();
        drop(first);
        let reopened = Journal::<Rec>::open_for_append(&path).unwrap();
        assert_eq!(reopened.records, vec![Rec(1), Rec(2), Rec(3)]);
        assert!(reopened.corrupt.is_none());
        drop(reopened);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn torn_tail_of_a_live_writer_is_never_truncated() {
        let dir = tempdir("live-tail");
        let path = dir.join("j.fojl");
        let mut writer = Journal::<Rec>::open_for_append(&path).unwrap().journal;
        writer.append(&Rec(1), None).ok().unwrap();
        // The writer is part-way through the next append: the frame's length
        // is on disk and the rest is not.
        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(&[5, 0, 0, 0, 9, 1]).unwrap();
        file.sync_all().unwrap();
        drop(file);
        let mid_write = fs::read(&path).unwrap();

        match Journal::<Rec>::open_for_append(&path) {
            Err(JournalError::Busy(_)) => {}
            other => panic!("a live writer's file was opened: {:?}", other.err()),
        }
        assert_eq!(fs::read(&path).unwrap(), mid_write, "not one byte was cut");
        assert!(
            kept(&dir, "torn").is_empty(),
            "nothing was copied out either"
        );

        // Once the writer is gone, the same tail is torn and is cut, with a copy.
        drop(writer);
        let mut next = Journal::<Rec>::open_for_append(&path).unwrap();
        assert_eq!(next.records, vec![Rec(1)]);
        next.journal.prepare().unwrap();
        let torn = kept(&dir, "torn");
        assert_eq!(torn.len(), 1);
        assert_eq!(fs::read(&torn[0]).unwrap(), [5, 0, 0, 0, 9, 1]);
        drop(next);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn final_frame_bitflip_is_corrupt_not_torn() {
        let (mut bytes, starts) = journal_of(&[Rec(1), Rec(2)]);
        bytes[starts[1] + 6] ^= 0x01;
        match parse_journal::<Rec>(&bytes).unwrap() {
            Parsed::Corrupt { records, corrupt } => {
                assert_eq!(corrupt.kind, CorruptKind::ChecksumMismatch);
                assert_eq!(corrupt.at, starts[1] as u64);
                assert_eq!(records, vec![Rec(1)]);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn corrupt_journal_is_set_aside_whole() {
        let (mut bytes, starts) = journal_of(&[Rec(1), Rec(2), Rec(3)]);
        bytes[starts[1] + 6] ^= 0x01;
        let dir = tempdir("aside");
        let path = dir.join("j.fojl");
        fs::write(&path, &bytes).unwrap();
        let opened = Journal::<Rec>::open_for_append(&path).unwrap();
        // The frame after the bad one still checks and is kept.
        assert_eq!(opened.records, vec![Rec(1), Rec(3)]);
        let salvaged = opened.corrupt.expect("corrupt");
        assert_eq!(fs::read(&salvaged.preserved).unwrap(), bytes);
        assert!(!path.exists(), "a fresh journal starts on the first append");
        drop(opened.journal);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn frame_matches_the_import_journal_check() {
        // The check is the first 16 bytes of BLAKE3 over length then payload.
        let framed = frame_record(b"abc");
        let mut hasher = blake3::Hasher::new();
        hasher.update(&3u32.to_le_bytes());
        hasher.update(b"abc");
        assert_eq!(&framed[..4], &3u32.to_le_bytes());
        assert_eq!(&framed[4..7], b"abc");
        assert_eq!(&framed[7..], &hasher.finalize().as_bytes()[..CHECK_LEN]);
    }

    #[test]
    fn unknown_version_is_a_hard_error() {
        let (mut bytes, _) = journal_of(&[Rec(1)]);
        bytes[7] = 2;
        assert!(parse_journal::<Rec>(&bytes).is_err());
    }
}
