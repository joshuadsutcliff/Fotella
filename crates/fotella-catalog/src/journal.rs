//! The import journal store (contract
//! `docs/2026-11-03-phase-3-import-journal-and-importstate-contract.md`,
//! sections 4 and 5).
//!
//! One file per shoot, `<dir>/<shoot hex>.fjournal`. Every write appends one
//! or more framed records with a single `write` and then `sync_data`s the
//! file; creating a shoot file also syncs the journal directory. The reader
//! ([`ImportJournal::open`]) never writes. Before the first append to a shoot
//! file in a session, a torn tail found at open is truncated to the last
//! complete record and synced; that is the only truncation the journal ever
//! performs.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use fotella_core::durable;

use crate::import::{
    encode_header, encode_payload, frame_payload, read_journal, shoot_erase_eligible, FailReason,
    ImportState, JournalError, Record, ShootId, ShootView, SourceIdentity, StateDetail, TornTail,
    HEADER_LEN, MAX_PAYLOAD,
};
use crate::library::RootId;

/// File name suffix of a shoot journal.
pub const JOURNAL_SUFFIX: &str = ".fjournal";

/// How many fresh ids [`ImportJournal::begin_shoot`] tries before giving up.
const BEGIN_RETRIES: usize = 8;

/// Errors from the journal store (contract section 4). A refused call writes
/// nothing.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// A read refusal: `NotAJournal`, `VersionTooNew`, `Corrupt` or `Io`.
    #[error(transparent)]
    Journal(#[from] JournalError),
    /// An I/O error writing or syncing.
    #[error("io error at {path}: {source}")]
    Io {
        /// The file or directory involved.
        path: PathBuf,
        /// Underlying error.
        source: io::Error,
    },
    /// No shoot with this id is in the journal.
    #[error("unknown shoot {0}")]
    UnknownShoot(ShootId),
    /// The shoot is sealed, so its manifest can no longer change.
    #[error("shoot {0} is sealed")]
    Sealed(ShootId),
    /// `seal` was given a count that differs from the intents present.
    #[error("shoot {shoot}: sealed count {sealed} differs from {intents} intents")]
    CountMismatch {
        /// The shoot.
        shoot: ShootId,
        /// The count passed to `seal`.
        sealed: u32,
        /// The intents recorded.
        intents: u32,
    },
    /// The transition is not in contract section 2.
    #[error("shoot {shoot} entry {entry}: illegal transition from {from:?} to {to}")]
    IllegalTransition {
        /// The shoot.
        shoot: ShootId,
        /// The entry.
        entry: u32,
        /// The entry's latest state, `None` when the entry is absent.
        from: Option<ImportState>,
        /// The requested state.
        to: ImportState,
    },
    /// The same state or intent was repeated with a different payload.
    #[error("shoot {shoot} entry {entry}: repeated with a different payload")]
    PayloadConflict {
        /// The shoot.
        shoot: ShootId,
        /// The entry.
        entry: u32,
    },
    /// `retire` was refused because an entry is not terminal.
    #[error("shoot {shoot} entry {entry} is not terminal")]
    NotTerminal {
        /// The shoot.
        shoot: ShootId,
        /// The first non-terminal entry.
        entry: u32,
    },
    /// An encoded payload exceeds `MAX_PAYLOAD`; nothing was written.
    #[error("record payload of {0} bytes exceeds the maximum")]
    PayloadTooLarge(usize),
}

struct ShootFile {
    path: PathBuf,
    records: Vec<Record>,
    /// Valid prefix length found at open (or after the last append).
    valid_len: u64,
    /// Torn tail found at open, cleared once repaired.
    torn: Option<TornTail>,
    /// Whether this session already repaired (or did not need to repair) the
    /// file before appending.
    truncated_this_session: bool,
}

/// The import journal store (contract section 4).
pub struct ImportJournal {
    dir: PathBuf,
    shoots: BTreeMap<ShootId, ShootFile>,
    torn_at_open: Vec<(ShootId, TornTail)>,
}

fn io_err(path: &Path, source: io::Error) -> StoreError {
    StoreError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// Generate a fresh shoot id (contract section 6, tag 1).
///
/// No random-number crate is in the graph, so the id is the first 8 bytes of
/// BLAKE3 over the current `SystemTime` in nanoseconds (i128 LE), the process
/// id, a process-wide atomic counter and the address of a stack local. The
/// counter makes ids distinct within a process; time, pid and address make a
/// collision across processes unlikely. [`ImportJournal::begin_shoot`] creates
/// the file with `create_new` and retries with a fresh id on `AlreadyExists`,
/// so a collision can never overwrite a journal.
pub fn new_shoot_id() -> ShootId {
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
    let mut id = [0u8; 8];
    id.copy_from_slice(&h.finalize().as_bytes()[..8]);
    ShootId::from_bytes(id)
}

/// Cut a torn tail back to `valid_len` and sync it, rewriting a torn header
/// whole, and return the length of what is left. This is the only truncation
/// the journal performs (contract section 4). It takes its own write handle:
/// Windows refuses `set_len` on an append-only handle, which lacks
/// `FILE_WRITE_DATA`, and appends stay on an append handle.
fn repair_torn(path: &Path, valid_len: u64) -> io::Result<u64> {
    let mut file = OpenOptions::new().write(true).open(path)?;
    file.set_len(valid_len)?;
    let repaired = if valid_len < HEADER_LEN as u64 {
        // A fresh handle is at offset 0, where the header belongs.
        file.set_len(0)?;
        file.write_all(&encode_header())?;
        HEADER_LEN as u64
    } else {
        valid_len
    };
    file.sync_data()?;
    Ok(repaired)
}

impl ImportJournal {
    /// Read every `*.fjournal` file in `dir` (contract section 4). A missing
    /// directory is an empty journal. Never writes: a file refused as
    /// `NotAJournal`, `VersionTooNew` or `Corrupt` is left untouched, and a
    /// torn tail is only reported (see [`ImportJournal::torn_tails`]).
    pub fn open(dir: &Path) -> Result<ImportJournal, StoreError> {
        let mut journal = ImportJournal {
            dir: dir.to_path_buf(),
            shoots: BTreeMap::new(),
            torn_at_open: Vec::new(),
        };
        let entries = match fs::read_dir(dir) {
            Ok(e) => e,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(journal),
            Err(e) => return Err(io_err(dir, e)),
        };
        for entry in entries {
            let entry = entry.map_err(|e| io_err(dir, e))?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let Some(stem) = name.strip_suffix(JOURNAL_SUFFIX) else {
                continue;
            };
            let Some(shoot) = ShootId::parse_hex(stem) else {
                continue;
            };
            let path = entry.path();
            let decoded = read_journal(&path)?;
            if !decoded.records.is_empty() {
                let view = ShootView::from_records(&decoded.records)?;
                if view.shoot != shoot {
                    return Err(JournalError::Corrupt {
                        offset: 0,
                        reason: format!("file {name} holds shoot {}", view.shoot),
                    }
                    .into());
                }
            }
            if let Some(t) = decoded.torn {
                journal.torn_at_open.push((shoot, t));
            }
            journal.shoots.insert(
                shoot,
                ShootFile {
                    path,
                    records: decoded.records,
                    valid_len: decoded.valid_len,
                    torn: decoded.torn,
                    truncated_this_session: false,
                },
            );
        }
        journal.torn_at_open.sort_by_key(|(s, _)| *s);
        Ok(journal)
    }

    /// The journal directory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Every shoot in the journal, sorted.
    pub fn shoots(&self) -> Vec<ShootId> {
        self.shoots.keys().copied().collect()
    }

    /// Each torn tail (or torn header) found at open.
    pub fn torn_tails(&self) -> Vec<(ShootId, TornTail)> {
        self.torn_at_open.clone()
    }

    /// The complete records of a shoot, in file order.
    pub fn records(&self, shoot: ShootId) -> Result<&[Record], StoreError> {
        Ok(&self.get(shoot)?.records)
    }

    fn get(&self, shoot: ShootId) -> Result<&ShootFile, StoreError> {
        self.shoots
            .get(&shoot)
            .ok_or(StoreError::UnknownShoot(shoot))
    }

    /// Open a new shoot (contract section 4): a fresh id, a new file created
    /// with `create_new`, the header and the `ShootOpened` record, `sync_data`
    /// on the file and a sync of the journal directory. The directory is
    /// created if missing, and its parent is synced when it was.
    pub fn begin_shoot(
        &mut self,
        root: RootId,
        erase_requested: bool,
    ) -> Result<ShootId, StoreError> {
        if !self.dir.is_dir() {
            fs::create_dir_all(&self.dir).map_err(|e| io_err(&self.dir, e))?;
            durable::sync_parent(&self.dir).map_err(|e| io_err(&self.dir, e))?;
        }
        let created = match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(d) => d.as_secs() as i64,
            Err(e) => -(e.duration().as_secs() as i64),
        };
        for _ in 0..BEGIN_RETRIES {
            let shoot = new_shoot_id();
            if self.shoots.contains_key(&shoot) {
                continue;
            }
            let record = Record::ShootOpened {
                shoot,
                root: root.clone(),
                created,
                erase_requested,
            };
            let frame = checked_frame(&record)?;
            let path = self.dir.join(format!("{}{JOURNAL_SUFFIX}", shoot.to_hex()));
            let mut file = match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(f) => f,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(io_err(&path, e)),
            };
            let mut buf = encode_header().to_vec();
            buf.extend_from_slice(&frame);
            file.write_all(&buf).map_err(|e| io_err(&path, e))?;
            file.sync_data().map_err(|e| io_err(&path, e))?;
            durable::sync_dir(&self.dir).map_err(|e| io_err(&self.dir, e))?;
            self.shoots.insert(
                shoot,
                ShootFile {
                    path,
                    records: vec![record],
                    valid_len: buf.len() as u64,
                    torn: None,
                    truncated_this_session: true,
                },
            );
            return Ok(shoot);
        }
        Err(io_err(
            &self.dir,
            io::Error::new(
                io::ErrorKind::AlreadyExists,
                "could not generate an unused shoot id",
            ),
        ))
    }

    /// Append `records` to a shoot file in one write, then `sync_data`.
    /// Repairs a torn tail found at open before the first append.
    fn append(&mut self, shoot: ShootId, records: Vec<Record>) -> Result<(), StoreError> {
        let mut buf = Vec::new();
        for r in &records {
            buf.extend_from_slice(&checked_frame(r)?);
        }
        let sf = self
            .shoots
            .get_mut(&shoot)
            .ok_or(StoreError::UnknownShoot(shoot))?;
        let path = sf.path.clone();
        if !sf.truncated_this_session {
            if sf.torn.is_some() {
                sf.valid_len = repair_torn(&path, sf.valid_len).map_err(|e| io_err(&path, e))?;
                sf.torn = None;
            }
            sf.truncated_this_session = true;
        }
        let mut file = OpenOptions::new()
            .append(true)
            .open(&path)
            .map_err(|e| io_err(&path, e))?;
        file.write_all(&buf).map_err(|e| io_err(&path, e))?;
        file.sync_data().map_err(|e| io_err(&path, e))?;
        sf.valid_len += buf.len() as u64;
        sf.records.extend(records);
        Ok(())
    }

    fn sealed_count(&self, shoot: ShootId) -> Result<Option<u32>, StoreError> {
        Ok(self.get(shoot)?.records.iter().find_map(|r| match r {
            Record::Sealed { file_count, .. } => Some(*file_count),
            _ => None,
        }))
    }

    fn intent_count(&self, shoot: ShootId) -> Result<u32, StoreError> {
        Ok(self
            .get(shoot)?
            .records
            .iter()
            .filter(|r| matches!(r, Record::Intent { .. }))
            .map(|r| match r {
                Record::Intent { entry, .. } => *entry,
                _ => 0,
            })
            .collect::<std::collections::BTreeSet<_>>()
            .len() as u32)
    }

    /// Record an entry's intent (contract section 4). An identical repeat is a
    /// no-op; a different payload is `PayloadConflict`; after `seal` it is
    /// `Sealed`. Entries are numbered from 0 without gaps.
    pub fn add_intent(
        &mut self,
        shoot: ShootId,
        entry: u32,
        source: SourceIdentity,
        destination: PathBuf,
    ) -> Result<(), StoreError> {
        // A file with no ShootOpened (a torn header) cannot take an intent.
        self.view(shoot)?;
        if self.sealed_count(shoot)?.is_some() {
            return Err(StoreError::Sealed(shoot));
        }
        if let Some((s, d)) = self.intent(shoot, entry)? {
            return if s == source && d == destination {
                Ok(())
            } else {
                Err(StoreError::PayloadConflict { shoot, entry })
            };
        }
        if entry != self.intent_count(shoot)? {
            return Err(StoreError::IllegalTransition {
                shoot,
                entry,
                from: None,
                to: ImportState::Intent,
            });
        }
        self.append(
            shoot,
            vec![Record::Intent {
                shoot,
                entry,
                source,
                destination,
            }],
        )
    }

    /// Seal the manifest (contract section 4). Refused if `file_count` differs
    /// from the intents present; an identical repeat is a no-op; a second seal
    /// with another count is `Sealed`.
    pub fn seal(&mut self, shoot: ShootId, file_count: u32) -> Result<(), StoreError> {
        if let Some(c) = self.sealed_count(shoot)? {
            return if c == file_count {
                Ok(())
            } else {
                Err(StoreError::Sealed(shoot))
            };
        }
        self.view(shoot)?;
        let intents = self.intent_count(shoot)?;
        if intents != file_count {
            return Err(StoreError::CountMismatch {
                shoot,
                sealed: file_count,
                intents,
            });
        }
        self.append(shoot, vec![Record::Sealed { shoot, file_count }])
    }

    /// Advance an entry (contract sections 2 and 4). An exact repeat of the
    /// latest detail is absorbed as a no-op before the transition table is
    /// consulted; the same state with another detail is `PayloadConflict`; a
    /// transition not in section 2 is `IllegalTransition`. Nothing is written
    /// on a refusal.
    pub fn advance(
        &mut self,
        shoot: ShootId,
        entry: u32,
        detail: StateDetail,
    ) -> Result<(), StoreError> {
        let to = detail.state();
        let Some(cur) = self.latest_detail(shoot, entry)? else {
            return Err(StoreError::IllegalTransition {
                shoot,
                entry,
                from: None,
                to,
            });
        };
        if cur == detail {
            return Ok(());
        }
        let from = cur.state();
        if from == to {
            return Err(StoreError::PayloadConflict { shoot, entry });
        }
        if !from.can_advance_to(to) {
            return Err(StoreError::IllegalTransition {
                shoot,
                entry,
                from: Some(from),
                to,
            });
        }
        // Erase verification can refuse a cataloged entry for these reasons.
        if from == ImportState::Cataloged
            && matches!(&detail, StateDetail::Failed { reason, .. }
                if !matches!(reason,
                    FailReason::EraseSourceChanged
                        | FailReason::EraseDestinationMissing
                        | FailReason::EraseDestinationChanged))
        {
            return Err(StoreError::IllegalTransition {
                shoot,
                entry,
                from: Some(from),
                to,
            });
        }
        self.append(
            shoot,
            vec![Record::State {
                shoot,
                entry,
                detail,
            }],
        )
    }

    /// Fail an entry (contract section 4): `advance` to `failed`, allowed from
    /// `intent`, `staged`, `published` or `verified`, and from `cataloged` with
    /// an erase refusal reason, idempotent for the same reason and text.
    pub fn fail(
        &mut self,
        shoot: ShootId,
        entry: u32,
        reason: FailReason,
        text: Option<String>,
    ) -> Result<(), StoreError> {
        self.advance(shoot, entry, StateDetail::Failed { reason, text })
    }

    /// Cancel a shoot (contract section 4): one `State(cancelled)` record for
    /// every entry whose latest state is `intent`, `staged`, `published` or
    /// `verified`, all in one write and one `sync_data`. `cataloged` and
    /// terminal entries stay as they are. With nothing to cancel, nothing is
    /// written. This does not remove staging files; the import engine does.
    pub fn cancel(&mut self, shoot: ShootId) -> Result<(), StoreError> {
        let view = self.view(shoot)?;
        let records: Vec<Record> = view
            .entries
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                matches!(
                    s,
                    ImportState::Intent
                        | ImportState::Staged
                        | ImportState::Published
                        | ImportState::Verified
                )
            })
            .map(|(e, _)| Record::State {
                shoot,
                entry: e as u32,
                detail: StateDetail::Cancelled,
            })
            .collect();
        if records.is_empty() {
            return Ok(());
        }
        self.append(shoot, records)
    }

    /// The read-only view of a shoot (contract section 4).
    pub fn view(&self, shoot: ShootId) -> Result<ShootView, StoreError> {
        Ok(ShootView::from_records(&self.get(shoot)?.records)?)
    }

    /// `shoot_erase_eligible(&view(shoot))` (contract section 12).
    pub fn erase_eligible(&self, shoot: ShootId) -> Result<bool, StoreError> {
        Ok(shoot_erase_eligible(&self.view(shoot)?))
    }

    /// The recorded intent of an entry, if any.
    pub fn intent(
        &self,
        shoot: ShootId,
        entry: u32,
    ) -> Result<Option<(SourceIdentity, PathBuf)>, StoreError> {
        Ok(self.get(shoot)?.records.iter().find_map(|r| match r {
            Record::Intent {
                entry: e,
                source,
                destination,
                ..
            } if *e == entry => Some((source.clone(), destination.clone())),
            _ => None,
        }))
    }

    /// The latest detail of an entry: the last `State` record, or
    /// `StateDetail::Intent` when only the `Intent` exists; `None` for an
    /// absent entry.
    pub fn latest_detail(
        &self,
        shoot: ShootId,
        entry: u32,
    ) -> Result<Option<StateDetail>, StoreError> {
        let mut latest = None;
        for r in &self.get(shoot)?.records {
            match r {
                Record::Intent { entry: e, .. } if *e == entry && latest.is_none() => {
                    latest = Some(StateDetail::Intent);
                }
                Record::State {
                    entry: e, detail, ..
                } if *e == entry => latest = Some(detail.clone()),
                _ => {}
            }
        }
        Ok(latest)
    }

    /// Retire a finished shoot (contract section 4): refused with
    /// `NotTerminal` unless every entry is terminal; then the file is removed
    /// (an absent file succeeds), the directory synced and the shoot dropped.
    pub fn retire(&mut self, shoot: ShootId) -> Result<(), StoreError> {
        let sf = self.get(shoot)?;
        if !sf.records.is_empty() {
            let view = self.view(shoot)?;
            if let Some(e) = view.entries.iter().position(|s| !s.is_terminal()) {
                return Err(StoreError::NotTerminal {
                    shoot,
                    entry: e as u32,
                });
            }
        }
        let path = sf.path.clone();
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(io_err(&path, e)),
        }
        durable::sync_dir(&self.dir).map_err(|e| io_err(&self.dir, e))?;
        self.shoots.remove(&shoot);
        Ok(())
    }
}

/// Encode and frame a record, refusing a payload over `MAX_PAYLOAD`.
fn checked_frame(record: &Record) -> Result<Vec<u8>, StoreError> {
    let payload = encode_payload(record);
    if payload.len() > MAX_PAYLOAD as usize {
        return Err(StoreError::PayloadTooLarge(payload.len()));
    }
    Ok(frame_payload(&payload))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "fotella-journal-repair-{}-{name}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir.join("f.fjournal")
    }

    #[test]
    fn repair_cuts_a_torn_tail_and_the_next_append_lands_after_it() {
        let path = scratch("tail");
        let mut clean = encode_header().to_vec();
        clean.extend_from_slice(b"whole");
        let mut torn = clean.clone();
        torn.extend_from_slice(b"partial");
        fs::write(&path, &torn).unwrap();

        assert_eq!(
            repair_torn(&path, clean.len() as u64).unwrap(),
            clean.len() as u64
        );
        assert_eq!(fs::read(&path).unwrap(), clean);

        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(b"next").unwrap();
        clean.extend_from_slice(b"next");
        assert_eq!(fs::read(&path).unwrap(), clean);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn repair_rewrites_a_torn_header_whole() {
        let path = scratch("header");
        fs::write(&path, &encode_header()[..HEADER_LEN / 2]).unwrap();

        assert_eq!(repair_torn(&path, 0).unwrap(), HEADER_LEN as u64);
        assert_eq!(fs::read(&path).unwrap(), encode_header());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
