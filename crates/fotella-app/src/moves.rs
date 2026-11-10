//! The move-intent journal and the startup recovery of interrupted moves.
//!
//! A move (`SidecarMetadata::move_photo_to`) touches four things in order: the
//! image file, the destination sidecar, the source sidecar and the index row.
//! Before the first step it appends an intent record here, and after the last
//! step a `done` record, each append fsynced. At startup,
//! [`recover_pending_moves`] finishes every intent without a `done`, before
//! the library opens, so the first scan never sees a half-moved tree.
//!
//! File format: a 5-byte header (the magic `FTMV` and a version byte, 1),
//! then frames. A frame is a little-endian `u32` payload length, the first 8
//! bytes of the payload's BLAKE3 hash, then the payload. A payload is a tag
//! byte (1 intent, 2 done, 3 refused) and a little-endian `u64` id; an intent
//! then carries the source byte length (`u64`), the source BLAKE3 (32 bytes)
//! and the source and destination paths (each a `u32` length and the bytes).
//!
//! Damage rules: a frame is torn only when the file ends before the frame's
//! declared end. A torn tail is copied to `<journal>.torn-<unix-seconds>` and
//! then truncated away. A complete frame whose checksum fails, a frame that
//! does not parse, or a short or wrong header is corrupt: the journal is
//! renamed to `<journal>.corrupt-<unix-seconds>` (never deleted), a fresh
//! journal is started, one notice is shown, and its intents are not
//! recovered. A newer version is a hard error that leaves the file untouched.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use fotella_catalog::CatalogIndex;

use crate::metadata::SidecarMetadata;

const MAGIC: &[u8; 4] = b"FTMV";
const VERSION: u8 = 1;
const HEADER_LEN: usize = 5;
const FRAME_HEAD: usize = 12;
/// No real frame comes near this; a larger declared length is corrupt.
const MAX_FRAME: usize = 1 << 20;

const TAG_INTENT: u8 = 1;
const TAG_DONE: u8 = 2;
const TAG_REFUSED: u8 = 3;

/// The journal beside the library index.
pub fn journal_path(index_path: &Path) -> PathBuf {
    index_path.with_file_name("moves.journal")
}

/// One move, as journaled before its first step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveIntent {
    pub id: u64,
    pub src: PathBuf,
    pub dst: PathBuf,
    /// The source file's byte length.
    pub len: u64,
    /// The source file's BLAKE3, 64 lowercase hex characters.
    pub blake3: String,
}

/// One journal record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Record {
    Intent(MoveIntent),
    Done(u64),
    /// Recovery refused this intent; it was shown once and is kept as is.
    Refused(u64),
}

/// Why a journal could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JournalError {
    /// A complete frame failed its checksum or did not parse, or the header
    /// is short or wrong.
    Corrupt { reason: String },
    /// Written by a newer Fotella.
    NewerVersion { found: u8 },
    Io { reason: String },
}

impl std::fmt::Display for JournalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            JournalError::Corrupt { reason } => write!(f, "corrupt: {reason}"),
            JournalError::NewerVersion { found } => write!(
                f,
                "written by a newer Fotella (version {found}, this one reads {VERSION})"
            ),
            JournalError::Io { reason } => f.write_str(reason),
        }
    }
}

/// What reading the journal found.
#[derive(Debug, Default)]
pub struct JournalRead {
    pub records: Vec<Record>,
    /// Where a torn tail was kept before it was truncated away.
    pub torn_kept: Option<PathBuf>,
}

fn io_err(path: &Path, e: impl std::fmt::Display) -> JournalError {
    JournalError::Io {
        reason: format!("{}: {e}", path.display()),
    }
}

fn checksum(payload: &[u8]) -> [u8; 8] {
    let hex = fotella_catalog::hash_bytes(payload);
    let mut out = [0u8; 8];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex.as_str()[i * 2..i * 2 + 2], 16).unwrap_or(0);
    }
    out
}

fn hex_to_bytes(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

fn bytes_to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(unix)]
fn path_bytes(p: &Path) -> Result<Vec<u8>, String> {
    use std::os::unix::ffi::OsStrExt;
    Ok(p.as_os_str().as_bytes().to_vec())
}

#[cfg(not(unix))]
fn path_bytes(p: &Path) -> Result<Vec<u8>, String> {
    p.to_str()
        .map(|s| s.as_bytes().to_vec())
        .ok_or_else(|| format!("{} is not a UTF-8 path", p.display()))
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

fn encode(record: &Record) -> Result<Vec<u8>, String> {
    let mut payload = Vec::new();
    match record {
        Record::Intent(i) => {
            payload.push(TAG_INTENT);
            payload.extend_from_slice(&i.id.to_le_bytes());
            payload.extend_from_slice(&i.len.to_le_bytes());
            let hash = hex_to_bytes(&i.blake3)
                .ok_or_else(|| format!("{} is not a BLAKE3 hex hash", i.blake3))?;
            payload.extend_from_slice(&hash);
            for p in [&i.src, &i.dst] {
                let b = path_bytes(p)?;
                let n = u32::try_from(b.len()).map_err(|_| "path too long".to_string())?;
                payload.extend_from_slice(&n.to_le_bytes());
                payload.extend_from_slice(&b);
            }
        }
        Record::Done(id) => {
            payload.push(TAG_DONE);
            payload.extend_from_slice(&id.to_le_bytes());
        }
        Record::Refused(id) => {
            payload.push(TAG_REFUSED);
            payload.extend_from_slice(&id.to_le_bytes());
        }
    }
    let n = u32::try_from(payload.len()).map_err(|_| "frame too long".to_string())?;
    let mut frame = Vec::with_capacity(FRAME_HEAD + payload.len());
    frame.extend_from_slice(&n.to_le_bytes());
    frame.extend_from_slice(&checksum(&payload));
    frame.extend_from_slice(&payload);
    Ok(frame)
}

fn decode(payload: &[u8]) -> Option<Record> {
    let take = |pos: &mut usize, n: usize| -> Option<&[u8]> {
        let out = payload.get(*pos..pos.checked_add(n)?)?;
        *pos += n;
        Some(out)
    };
    let u64_at = |pos: &mut usize| -> Option<u64> {
        let b = take(pos, 8)?;
        Some(u64::from_le_bytes(b.try_into().ok()?))
    };
    let mut pos = 0;
    let tag = *take(&mut pos, 1)?.first()?;
    let id = u64_at(&mut pos)?;
    let record = match tag {
        TAG_DONE => Record::Done(id),
        TAG_REFUSED => Record::Refused(id),
        TAG_INTENT => {
            let len = u64_at(&mut pos)?;
            let hash = bytes_to_hex(take(&mut pos, 32)?);
            let mut paths = Vec::new();
            for _ in 0..2 {
                let n = u32::from_le_bytes(take(&mut pos, 4)?.try_into().ok()?) as usize;
                paths.push(path_from(take(&mut pos, n)?)?);
            }
            let dst = paths.pop()?;
            let src = paths.pop()?;
            Record::Intent(MoveIntent {
                id,
                src,
                dst,
                len,
                blake3: hash,
            })
        }
        _ => return None,
    };
    (pos == payload.len()).then_some(record)
}

fn header() -> Vec<u8> {
    let mut h = MAGIC.to_vec();
    h.push(VERSION);
    h
}

fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

/// `<path><tag><unix-seconds>`, with `-N` added when that name is taken.
fn aside_name(path: &Path, tag: &str) -> PathBuf {
    let base = format!("{}{tag}{}", path.display(), unix_seconds());
    let mut candidate = PathBuf::from(&base);
    let mut n = 1;
    while std::fs::symlink_metadata(&candidate).is_ok() {
        candidate = PathBuf::from(format!("{base}-{n}"));
        n += 1;
    }
    candidate
}

/// Sync the directory holding `path`, so a create or rename in it is durable.
fn sync_parent(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let dir = match path.parent() {
            Some(d) if !d.as_os_str().is_empty() => d,
            _ => Path::new("."),
        };
        File::open(dir)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Read the journal at `path`. A missing or empty file has no records. A torn
/// tail is kept beside the journal and truncated away (the only write this
/// does); corruption and a newer version change nothing.
pub fn read_journal(path: &Path) -> Result<JournalRead, JournalError> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(JournalRead::default()),
        Err(e) => return Err(io_err(path, e)),
    };
    if bytes.is_empty() {
        return Ok(JournalRead::default());
    }
    if bytes.len() < HEADER_LEN {
        return Err(JournalError::Corrupt {
            reason: format!("the header is {} bytes, short of {HEADER_LEN}", bytes.len()),
        });
    }
    if &bytes[..4] != MAGIC {
        return Err(JournalError::Corrupt {
            reason: "the header is not a Fotella move journal".into(),
        });
    }
    match bytes[4] {
        VERSION => {}
        v if v > VERSION => return Err(JournalError::NewerVersion { found: v }),
        v => {
            return Err(JournalError::Corrupt {
                reason: format!("unknown version {v}"),
            })
        }
    }
    let mut out = JournalRead::default();
    let mut pos = HEADER_LEN;
    while pos < bytes.len() {
        let rest = bytes.len() - pos;
        let torn = if rest < FRAME_HEAD {
            true
        } else {
            let n = u32::from_le_bytes(bytes[pos..pos + 4].try_into().unwrap_or([0; 4])) as usize;
            if n > MAX_FRAME {
                return Err(JournalError::Corrupt {
                    reason: format!("the frame at byte {pos} declares {n} bytes"),
                });
            }
            if rest < FRAME_HEAD + n {
                true
            } else {
                let payload = &bytes[pos + FRAME_HEAD..pos + FRAME_HEAD + n];
                if bytes[pos + 4..pos + FRAME_HEAD] != checksum(payload) {
                    return Err(JournalError::Corrupt {
                        reason: format!("the frame at byte {pos} fails its checksum"),
                    });
                }
                let record = decode(payload).ok_or_else(|| JournalError::Corrupt {
                    reason: format!("the frame at byte {pos} does not parse"),
                })?;
                out.records.push(record);
                pos += FRAME_HEAD + n;
                false
            }
        };
        if torn {
            let kept = aside_name(path, ".torn-");
            let mut f = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&kept)
                .map_err(|e| io_err(&kept, e))?;
            f.write_all(&bytes[pos..]).map_err(|e| io_err(&kept, e))?;
            f.sync_all().map_err(|e| io_err(&kept, e))?;
            sync_parent(&kept).map_err(|e| io_err(&kept, e))?;
            let j = OpenOptions::new()
                .write(true)
                .open(path)
                .map_err(|e| io_err(path, e))?;
            j.set_len(pos as u64).map_err(|e| io_err(path, e))?;
            j.sync_all().map_err(|e| io_err(path, e))?;
            out.torn_kept = Some(kept);
            break;
        }
    }
    Ok(out)
}

/// Replace the journal with `records`, atomically (temp file, sync, rename,
/// directory sync). Writes nothing when the bytes would not change.
fn rewrite(path: &Path, records: &[Record]) -> Result<(), String> {
    let mut bytes = header();
    for r in records {
        bytes.extend(encode(r)?);
    }
    if std::fs::read(path).ok().as_deref() == Some(bytes.as_slice()) {
        return Ok(());
    }
    let tmp = PathBuf::from(format!("{}.tmp", path.display()));
    let write = || -> std::io::Result<()> {
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)?;
        sync_parent(path)
    };
    write().map_err(|e| format!("{}: {e}", path.display()))
}

/// The append side of the journal, held by the metadata store.
pub struct MoveJournal {
    path: PathBuf,
    lock: Mutex<()>,
    next: AtomicU64,
}

impl MoveJournal {
    pub fn new(path: PathBuf) -> MoveJournal {
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(1);
        MoveJournal {
            path,
            lock: Mutex::new(()),
            next: AtomicU64::new(seed),
        }
    }

    /// Append `record`, fsynced. A new journal gets its header first and its
    /// directory synced. A journal whose header is not this version's is
    /// refused, never appended to.
    fn append(&self, record: &Record) -> Result<(), String> {
        let frame = encode(record)?;
        let _held = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let named = |e: std::io::Error| format!("move journal {}: {e}", self.path.display());
        let (mut f, created) = match OpenOptions::new()
            .append(true)
            .create_new(true)
            .open(&self.path)
        {
            Ok(f) => (f, true),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let f = OpenOptions::new()
                    .read(true)
                    .append(true)
                    .open(&self.path)
                    .map_err(named)?;
                (f, false)
            }
            Err(e) => return Err(named(e)),
        };
        let len = f.metadata().map_err(named)?.len();
        if len == 0 {
            f.write_all(&header()).map_err(named)?;
        } else {
            let mut head = [0u8; HEADER_LEN];
            let read = std::io::Read::read_exact(&mut (&f), &mut head);
            if read.is_err() || &head[..4] != MAGIC || head[4] != VERSION {
                return Err(format!(
                    "move journal {} is not one this Fotella writes; the move is refused",
                    self.path.display()
                ));
            }
        }
        f.write_all(&frame).map_err(named)?;
        f.sync_data().map_err(named)?;
        if created {
            sync_parent(&self.path).map_err(named)?;
        }
        Ok(())
    }

    /// Journal the intent to move `src` to `dst`; returns its id.
    pub fn append_intent(
        &self,
        src: &Path,
        dst: &Path,
        len: u64,
        blake3: &str,
    ) -> Result<u64, String> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.append(&Record::Intent(MoveIntent {
            id,
            src: src.to_path_buf(),
            dst: dst.to_path_buf(),
            len,
            blake3: blake3.to_string(),
        }))?;
        Ok(id)
    }

    pub fn append_done(&self, id: u64) -> Result<(), String> {
        self.append(&Record::Done(id))
    }

    fn append_refused(&self, id: u64) -> Result<(), String> {
        self.append(&Record::Refused(id))
    }
}

/// What startup recovery did with one intent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MoveOutcome {
    /// The move was finished.
    Completed,
    /// The move never reached its image step; marked done, nothing written.
    NotStarted,
    /// A folder of the move is absent (its volume is not mounted); kept.
    Pending,
    /// Recovery could not finish it safely. Shown once, never resolved.
    Refused { reason: String },
}

/// What [`recover_pending_moves`] did.
#[derive(Debug, Default)]
pub struct StartupMoves {
    /// Each intent recovery ran on this time, in journal order.
    pub outcomes: Vec<(MoveIntent, MoveOutcome)>,
    /// One line each, for the library notice area.
    pub notices: Vec<String>,
}

/// The sentence shown for a refused intent. It names both paths.
pub fn refusal_notice(intent: &MoveIntent, reason: &str) -> String {
    format!(
        "An interrupted move was left as is and needs your attention: from {} to {}: {reason}",
        intent.src.display(),
        intent.dst.display()
    )
}

/// Finish the moves the journal at `journal_path` holds without a `done`,
/// in order, on a store over the index at `index_path` that is dropped
/// before this returns. Then compact the journal: only intents still pending
/// or refused survive. Never fails; what went wrong is in the notices.
/// Call after the index startup check and before the library opens, and not
/// at all when the index is unusable. `index_was_rebuilt` is true when the
/// startup check replaced the index with a fresh one: a move whose row is
/// then absent at both paths is still finished (file and sidecar steps), and
/// the first scan projects its row.
pub fn recover_pending_moves(
    index_path: &Path,
    journal_path: &Path,
    index_was_rebuilt: bool,
) -> StartupMoves {
    let mut out = StartupMoves::default();
    let read = match read_journal(journal_path) {
        Ok(read) => read,
        Err(JournalError::NewerVersion { found }) => {
            out.notices.push(format!(
                "The move journal {} was written by a newer Fotella (version {found}); \
                 interrupted moves were not recovered and the file is left as is",
                journal_path.display()
            ));
            return out;
        }
        Err(JournalError::Corrupt { reason }) => {
            let aside = aside_name(journal_path, ".corrupt-");
            let moved = std::fs::rename(journal_path, &aside)
                .and_then(|()| sync_parent(&aside))
                .map_err(|e| e.to_string())
                .and_then(|()| rewrite(journal_path, &[]));
            out.notices.push(match moved {
                Ok(()) => format!(
                    "The move journal was damaged ({reason}); it is kept at {} and its \
                     moves were not recovered",
                    aside.display()
                ),
                Err(e) => format!(
                    "The move journal {} was damaged ({reason}) and could not be set aside: {e}",
                    journal_path.display()
                ),
            });
            return out;
        }
        Err(JournalError::Io { reason }) => {
            out.notices
                .push(format!("The move journal could not be read: {reason}"));
            return out;
        }
    };
    let mut done = std::collections::BTreeSet::new();
    let mut refused = std::collections::BTreeSet::new();
    for r in &read.records {
        match r {
            Record::Done(id) => {
                done.insert(*id);
            }
            Record::Refused(id) => {
                refused.insert(*id);
            }
            Record::Intent(_) => {}
        }
    }
    let open: Vec<MoveIntent> = read
        .records
        .iter()
        .filter_map(|r| match r {
            Record::Intent(i) if !done.contains(&i.id) && !refused.contains(&i.id) => {
                Some(i.clone())
            }
            _ => None,
        })
        .collect();
    if !open.is_empty() {
        let index = match CatalogIndex::open(index_path) {
            Ok(index) => index,
            Err(e) => {
                out.notices.push(format!(
                    "Interrupted moves were not recovered: the index {} did not open: {e}",
                    index_path.display()
                ));
                return out;
            }
        };
        let store = SidecarMetadata::new(index, None);
        let journal = MoveJournal::new(journal_path.to_path_buf());
        for intent in open {
            let outcome = recover_one(&store, &intent, index_was_rebuilt);
            let recorded = match &outcome {
                MoveOutcome::Completed | MoveOutcome::NotStarted => {
                    journal.append_done(intent.id).map(|()| {
                        done.insert(intent.id);
                    })
                }
                MoveOutcome::Refused { reason } => {
                    out.notices.push(refusal_notice(&intent, reason));
                    journal.append_refused(intent.id).map(|()| {
                        refused.insert(intent.id);
                    })
                }
                MoveOutcome::Pending => Ok(()),
            };
            if let Err(e) = recorded {
                out.notices.push(e);
            }
            out.outcomes.push((intent, outcome));
        }
        drop(store);
    }
    // Compaction: keep each intent not done, and its refused marker.
    let mut kept = Vec::new();
    for r in &read.records {
        if let Record::Intent(i) = r {
            if !done.contains(&i.id) {
                kept.push(r.clone());
                if refused.contains(&i.id) {
                    kept.push(Record::Refused(i.id));
                }
            }
        }
    }
    let exists = std::fs::symlink_metadata(journal_path).is_ok();
    if exists {
        if let Err(e) = rewrite(journal_path, &kept) {
            out.notices
                .push(format!("The move journal could not be compacted: {e}"));
        }
    }
    out
}

fn recover_one(
    store: &SidecarMetadata,
    intent: &MoveIntent,
    index_was_rebuilt: bool,
) -> MoveOutcome {
    let folder_absent = |p: &Path| !p.parent().is_some_and(Path::is_dir);
    if folder_absent(&intent.src) || folder_absent(&intent.dst) {
        return MoveOutcome::Pending;
    }
    let src_is_file = std::fs::metadata(&intent.src)
        .map(|m| m.is_file())
        .unwrap_or(false);
    if src_is_file && std::fs::symlink_metadata(&intent.dst).is_err() {
        return MoveOutcome::NotStarted;
    }
    match store.recover_move_expecting(
        &intent.src,
        &intent.dst,
        Some((intent.len, &intent.blake3)),
        index_was_rebuilt,
    ) {
        Ok(_) => MoveOutcome::Completed,
        Err(reason) => MoveOutcome::Refused { reason },
    }
}
