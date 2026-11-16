//! The move-intent journal and the startup recovery of interrupted moves.
//!
//! A move (`SidecarMetadata::move_photo_to`) touches four things in order: the
//! image file, the destination sidecar, the source sidecar and the index row.
//! Before the first step it appends an intent record here, and after the last
//! step a `done` record, each append synced. At startup,
//! [`recover_pending_moves`] finishes every intent without a `done`, before
//! the library opens, so the first scan never sees a half-moved tree.
//!
//! The journal is `state_dir()/moves.journal` (see [`journal_path`]). With
//! `--index`, state is the index directory, so the path is the one an earlier
//! build used. The file is the shared [`fotella_core::journal::Journal`] with
//! the magic `FOTMOVJ`, so the framing, the check, torn versus corrupt, the
//! `.torn-` copy and the `.corrupt-` quarantine are that type's rules and not
//! a copy of them. A payload is a tag byte (1 intent, 2 done, 3 refused) and a
//! little-endian `u64` id. An intent then carries the source byte length
//! (`u64`), the source BLAKE3 (32 bytes) and the source and destination paths
//! (each a `u32` length and the bytes).
//!
//! A corrupt journal is renamed to `moves.journal.corrupt-<seconds>`, never
//! deleted or truncated. The records that still check are written again to
//! the fresh journal, so an intent whose own frame checks never vanishes. One
//! notice names the kept file.
//!
//! The earlier build wrote a journal in its own format (the 5 byte header
//! `FTMV` and version 1) beside the index. [`recover_pending_moves`] reads such
//! a file once: its open intents and refusals are written to the new journal,
//! and the old file is kept as `<name>.legacy-<seconds>`.

use std::collections::BTreeSet;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use fotella_catalog::CatalogIndex;
use fotella_core::journal::{
    frame_record, Journal, JournalError, JournalRecord, Opened, JOURNAL_VERSION,
};

use crate::metadata::SidecarMetadata;

/// The journal's 7 byte magic.
pub const MOVE_JOURNAL_MAGIC: [u8; 7] = *b"FOTMOVJ";
/// The file name, in the state directory.
pub const JOURNAL_NAME: &str = "moves.journal";

const TAG_INTENT: u8 = 1;
const TAG_DONE: u8 = 2;
const TAG_REFUSED: u8 = 3;

/// How long an append waits for another handle on the same journal.
const BUSY_WAIT: Duration = Duration::from_secs(5);
const BUSY_STEP: Duration = Duration::from_millis(10);

/// The journal in the state directory `state_dir` (`fotella_core::state_dir`).
pub fn journal_path(state_dir: &Path) -> PathBuf {
    state_dir.join(JOURNAL_NAME)
}

/// Where an earlier build kept the journal: beside the index.
pub fn legacy_journal_path(index_path: &Path) -> PathBuf {
    index_path.with_file_name(JOURNAL_NAME)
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
    /// Recovery refused this intent. It was shown once and is kept as is.
    Refused(u64),
}

impl Record {
    fn id(&self) -> u64 {
        match self {
            Record::Intent(i) => i.id,
            Record::Done(id) | Record::Refused(id) => *id,
        }
    }
}

impl JournalRecord for Record {
    const LABEL: &'static str = "move journal";
    const MAGIC: [u8; 7] = MOVE_JOURNAL_MAGIC;

    fn encode(&self) -> Vec<u8> {
        // A record that cannot encode (a path that is not UTF-8 on Windows, or
        // a hash that is not hex) is refused before it reaches the journal,
        // in `MoveJournal::append`, so this never sees one.
        encode_payload(self).unwrap_or_default()
    }

    fn decode(payload: &[u8]) -> Option<Record> {
        decode_payload(payload)
    }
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

/// The payload of `record`. The same bytes the earlier build framed.
fn encode_payload(record: &Record) -> Result<Vec<u8>, String> {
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
    Ok(payload)
}

fn decode_payload(payload: &[u8]) -> Option<Record> {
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

fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

/// `<path>.<tag>-<unix-seconds>`, with `-N` added when that name is taken.
fn kept_name(path: &Path, tag: &str) -> PathBuf {
    let base = format!("{}.{tag}-{}", path.display(), unix_seconds());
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
    match path.parent() {
        Some(d) if !d.as_os_str().is_empty() => fotella_core::durable::sync_dir(d),
        _ => Ok(()),
    }
}

/// An open journal handle and what opening it found.
struct OpenJournal {
    journal: Journal<Record>,
    records: Vec<Record>,
    /// One line for the notice area when the journal was corrupt.
    notice: Option<String>,
}

/// Open the journal at `path` for append, waiting up to [`BUSY_WAIT`] for
/// another handle on it. A corrupt journal is set aside by the shared type,
/// and the records that still check are written to the fresh one, in order.
fn open_journal(path: &Path) -> Result<OpenJournal, String> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("move journal {}: {e}", path.display()))?;
    }
    let started = std::time::Instant::now();
    let Opened {
        mut journal,
        records,
        corrupt,
    } = loop {
        match Journal::<Record>::open_for_append(path) {
            Ok(opened) => break opened,
            Err(JournalError::Busy(_)) if started.elapsed() < BUSY_WAIT => {
                std::thread::sleep(BUSY_STEP);
            }
            Err(e) => return Err(format!("move journal {}: {e}", path.display())),
        }
    };
    let notice = match corrupt {
        None => None,
        Some(salvaged) => {
            for r in &records {
                journal.append(r, None).map_err(|f| {
                    format!(
                        "move journal {}: a kept record could not be written again: {}",
                        path.display(),
                        f.error
                    )
                })?;
            }
            Some(format!(
                "The move journal was damaged at byte {}. It is kept at {} and the {} records \
                 that still check were carried forward",
                salvaged.corrupt.at,
                salvaged.preserved.display(),
                records.len()
            ))
        }
    };
    Ok(OpenJournal {
        journal,
        records,
        notice,
    })
}

/// Replace the journal under `held` with `records`: temp file, sync, rename,
/// directory sync. The caller holds the journal's lock. Writes nothing when
/// the bytes would not change. A torn tail is kept first by `prepare`.
fn compact(held: &mut Journal<Record>, records: &[Record]) -> Result<(), String> {
    let path = held.path().to_path_buf();
    let named = |e: std::io::Error| format!("{}: {e}", path.display());
    held.prepare().map_err(named)?;
    let mut bytes = MOVE_JOURNAL_MAGIC.to_vec();
    bytes.push(JOURNAL_VERSION);
    for r in records {
        bytes.extend(frame_record(&encode_payload(r)?));
    }
    if std::fs::read(&path).ok().as_deref() == Some(bytes.as_slice()) {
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
        fotella_core::durable::flush_file(&f)?;
        std::fs::rename(&tmp, &path)?;
        sync_parent(&path)
    };
    write().map_err(named)
}

/// The append side of the journal, held by the metadata store. Each append
/// opens the shared journal, takes its lock, appends one record and lets go,
/// so a second store on the same journal waits for the lock and never fails.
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

    /// Append `record`, synced. A record that cannot encode is refused and
    /// the journal is not opened.
    fn append(&self, record: &Record) -> Result<(), String> {
        encode_payload(record).map_err(|e| format!("move journal: {e}"))?;
        let _held = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut open = open_journal(&self.path)?;
        if let Some(notice) = &open.notice {
            eprintln!("{notice}");
        }
        open.journal
            .append(record, None)
            .map_err(|f| format!("move journal {}: {}", self.path.display(), f.error))
    }

    /// Journal the intent to move `src` to `dst`. Returns its id.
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
}

/// What startup recovery did with one intent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MoveOutcome {
    /// The move was finished.
    Completed,
    /// The move never reached its image step. Marked done, nothing written.
    NotStarted,
    /// A folder of the move is absent (its volume is not mounted). Kept.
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

/// The earlier build's journal format, read only to adopt its intents.
mod legacy {
    use super::{decode_payload, Record};

    pub const MAGIC: &[u8; 4] = b"FTMV";
    const VERSION: u8 = 1;
    const HEADER_LEN: usize = 5;
    const FRAME_HEAD: usize = 12;
    const MAX_FRAME: usize = 1 << 20;

    pub enum Read {
        Records(Vec<Record>),
        Corrupt(String),
        Newer(u8),
    }

    fn checksum(payload: &[u8]) -> [u8; 8] {
        let hex = fotella_catalog::hash_bytes(payload);
        let mut out = [0u8; 8];
        for (i, b) in out.iter_mut().enumerate() {
            *b = u8::from_str_radix(&hex.as_str()[i * 2..i * 2 + 2], 16).unwrap_or(0);
        }
        out
    }

    /// Whether `bytes` start with the earlier build's magic.
    pub fn is_legacy(bytes: &[u8]) -> bool {
        bytes.starts_with(MAGIC)
    }

    /// The records of an earlier build's journal. A torn tail is ignored: the
    /// whole file is kept aside after adoption, tail and all.
    pub fn parse(bytes: &[u8]) -> Read {
        if bytes.len() < HEADER_LEN || !is_legacy(bytes) {
            return Read::Corrupt("the header is short or wrong".into());
        }
        match bytes[4] {
            VERSION => {}
            v if v > VERSION => return Read::Newer(v),
            v => return Read::Corrupt(format!("unknown version {v}")),
        }
        let mut records = Vec::new();
        let mut pos = HEADER_LEN;
        while bytes.len() - pos >= FRAME_HEAD {
            let n = u32::from_le_bytes(bytes[pos..pos + 4].try_into().unwrap_or([0; 4])) as usize;
            if n > MAX_FRAME {
                return Read::Corrupt(format!("the frame at byte {pos} declares {n} bytes"));
            }
            if bytes.len() - pos < FRAME_HEAD + n {
                break;
            }
            let payload = &bytes[pos + FRAME_HEAD..pos + FRAME_HEAD + n];
            if bytes[pos + 4..pos + FRAME_HEAD] != checksum(payload) {
                return Read::Corrupt(format!("the frame at byte {pos} fails its checksum"));
            }
            match decode_payload(payload) {
                Some(r) => records.push(r),
                None => return Read::Corrupt(format!("the frame at byte {pos} does not parse")),
            }
            pos += FRAME_HEAD + n;
        }
        Read::Records(records)
    }
}

/// The intents an earlier build's journal leaves open, and their refusals.
fn open_records(records: &[Record]) -> Vec<Record> {
    let done: BTreeSet<u64> = records
        .iter()
        .filter_map(|r| match r {
            Record::Done(id) => Some(*id),
            _ => None,
        })
        .collect();
    let refused: BTreeSet<u64> = records
        .iter()
        .filter_map(|r| match r {
            Record::Refused(id) => Some(*id),
            _ => None,
        })
        .collect();
    let mut out = Vec::new();
    for r in records {
        if let Record::Intent(i) = r {
            if !done.contains(&i.id) {
                out.push(r.clone());
                if refused.contains(&i.id) {
                    out.push(Record::Refused(i.id));
                }
            }
        }
    }
    out
}

/// Adopt the earlier build's journal at `old`, if one is there: its open
/// intents and refusals are appended to `open` (skipping ids it already
/// holds), then the old file is kept as `<old>.legacy-<seconds>`. A crash
/// between the two steps repeats the adoption, and the id check makes the
/// repeat write nothing new.
///
/// When `old` is the new journal's own path (an `--index` scope), the caller
/// has already moved it to `<old>.adopting` so the new journal can open, and
/// this reads that file.
fn adopt_legacy(old: &Path, open: &mut OpenJournal, notices: &mut Vec<String>) {
    let adopting = PathBuf::from(format!("{}.adopting", old.display()));
    let source = if adopting.exists() {
        adopting
    } else {
        old.to_path_buf()
    };
    let bytes = match std::fs::read(&source) {
        Ok(b) if legacy::is_legacy(&b) => b,
        _ => return,
    };
    let records = match legacy::parse(&bytes) {
        legacy::Read::Records(records) => records,
        legacy::Read::Newer(v) => {
            notices.push(format!(
                "The earlier move journal {} was written by a newer Fotella (version {v}). Its \
                 moves were not recovered and the file is left as is",
                source.display()
            ));
            return;
        }
        legacy::Read::Corrupt(reason) => {
            let aside = kept_name(old, "corrupt");
            let moved = std::fs::rename(&source, &aside).and_then(|()| sync_parent(&aside));
            notices.push(match moved {
                Ok(()) => format!(
                    "The earlier move journal was damaged ({reason}). It is kept at {} and its \
                     moves were not recovered",
                    aside.display()
                ),
                Err(e) => format!(
                    "The earlier move journal {} was damaged ({reason}) and could not be set \
                     aside: {e}",
                    source.display()
                ),
            });
            return;
        }
    };
    let held: BTreeSet<(u8, u64)> = open.records.iter().map(record_key).collect();
    for r in open_records(&records) {
        if held.contains(&record_key(&r)) {
            continue;
        }
        if let Err(f) = open.journal.append(&r, None) {
            notices.push(format!(
                "The earlier move journal {} could not be carried over: {}. It is left in place \
                 and read again at the next start",
                source.display(),
                f.error
            ));
            return;
        }
        open.records.push(r);
    }
    let kept = kept_name(old, "legacy");
    if let Err(e) = std::fs::rename(&source, &kept).and_then(|()| sync_parent(&kept)) {
        notices.push(format!(
            "The earlier move journal {} was carried over but could not be renamed: {e}",
            source.display()
        ));
    }
}

fn record_key(r: &Record) -> (u8, u64) {
    let tag = match r {
        Record::Intent(_) => TAG_INTENT,
        Record::Done(_) => TAG_DONE,
        Record::Refused(_) => TAG_REFUSED,
    };
    (tag, r.id())
}

/// Move an earlier build's file at the new journal's own path to
/// `<path>.adopting`, so the shared type can open a fresh journal there.
fn clear_own_path(journal_path: &Path) -> Result<(), String> {
    let adopting = PathBuf::from(format!("{}.adopting", journal_path.display()));
    let is_old = std::fs::read(journal_path)
        .map(|b| legacy::is_legacy(&b))
        .unwrap_or(false);
    if !is_old || adopting.exists() {
        return Ok(());
    }
    fotella_core::rename_no_replace(journal_path, &adopting)
        .and_then(|()| sync_parent(&adopting))
        .map_err(|e| {
            format!(
                "The earlier move journal {} could not be set aside to start the new one: {e}",
                journal_path.display()
            )
        })
}

/// Finish the moves the journal at `journal_path` holds without a `done`, in
/// order, on a store over the index at `index_path` that is dropped before
/// this returns. Then compact the journal: only intents still pending or
/// refused survive. Never fails. What went wrong is in the notices.
///
/// `journal_path` is [`journal_path`] of the state directory. An earlier
/// build's journal beside the index ([`legacy_journal_path`]), or in the old
/// format at `journal_path` itself, is read once and its open intents join
/// the new journal before recovery runs.
///
/// Call after the instance lock and the index startup check, before the
/// library opens, and not at all when the index is unusable.
/// `index_was_rebuilt` is true when the startup check replaced the index with
/// a fresh one: a move whose row is then absent at both paths is still
/// finished (file and sidecar steps), and the first scan projects its row.
pub fn recover_pending_moves(
    index_path: &Path,
    journal_path: &Path,
    index_was_rebuilt: bool,
) -> StartupMoves {
    let mut out = StartupMoves::default();
    if let Err(notice) = clear_own_path(journal_path) {
        out.notices.push(notice);
        return out;
    }
    let mut open = match open_journal(journal_path) {
        Ok(open) => open,
        Err(reason) => {
            out.notices.push(format!(
                "Interrupted moves were not recovered: {reason}. The journal is left as is"
            ));
            return out;
        }
    };
    // A corrupt journal was set aside: a fresh one is written even when no
    // record survived, so the next start reads a whole journal.
    let set_aside = open.notice.is_some();
    if let Some(notice) = open.notice.take() {
        out.notices.push(notice);
    }
    let mut olds = vec![journal_path.to_path_buf()];
    let beside_index = legacy_journal_path(index_path);
    if beside_index != journal_path {
        olds.push(beside_index);
    }
    for old in &olds {
        adopt_legacy(old, &mut open, &mut out.notices);
    }

    let mut done = BTreeSet::new();
    let mut refused = BTreeSet::new();
    for r in &open.records {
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
    let pending: Vec<MoveIntent> = open
        .records
        .iter()
        .filter_map(|r| match r {
            Record::Intent(i) if !done.contains(&i.id) && !refused.contains(&i.id) => {
                Some(i.clone())
            }
            _ => None,
        })
        .collect();
    if !pending.is_empty() {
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
        for intent in pending {
            let outcome = recover_one(&store, &intent, index_was_rebuilt);
            let mark = match &outcome {
                MoveOutcome::Completed | MoveOutcome::NotStarted => Some(Record::Done(intent.id)),
                MoveOutcome::Refused { reason } => {
                    out.notices.push(refusal_notice(&intent, reason));
                    Some(Record::Refused(intent.id))
                }
                MoveOutcome::Pending => None,
            };
            if let Some(mark) = mark {
                match open.journal.append(&mark, None) {
                    Ok(()) => {
                        match mark {
                            Record::Done(id) => done.insert(id),
                            _ => refused.insert(intent.id),
                        };
                    }
                    Err(f) => out.notices.push(format!(
                        "move journal {}: {}",
                        journal_path.display(),
                        f.error
                    )),
                }
            }
            out.outcomes.push((intent, outcome));
        }
        drop(store);
    }
    // Compaction: keep each intent not done, and its refused marker.
    let mut kept = Vec::new();
    for r in &open.records {
        if let Record::Intent(i) = r {
            if !done.contains(&i.id) {
                kept.push(r.clone());
                if refused.contains(&i.id) {
                    kept.push(Record::Refused(i.id));
                }
            }
        }
    }
    if set_aside || std::fs::symlink_metadata(journal_path).is_ok() {
        if let Err(e) = compact(&mut open.journal, &kept) {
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
