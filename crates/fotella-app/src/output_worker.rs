//! The application's output jobs: the [`OutputSurface`] the gallery talks to.
//!
//! Contract: `docs/2026-11-06-phase-6a-print-contract.md`, sections 5, 6, 8.
//!
//! `enqueue` captures every source before it returns. One worker thread then
//! runs the jobs in order, so `jobs()` only reads a table and never waits for
//! a job. Spool submissions are journalled in an app-owned append-only file
//! beside `library.sqlite`: the intent is synced before the spooler is called,
//! and an intent with no resolved outcome comes back as `unknown` on the next
//! open. Nothing here retries by itself. The only retry path is
//! [`OutputSurface::retry_unknown`], which needs the dialog's proof.
//!
//! Journal file `output-journal.fojl`: the 8 byte header `FOTOUTJ` + version,
//! then frames from `fotella_catalog::import::frame_payload` (u32 LE length,
//! payload, 16 byte BLAKE3 check). A frame is torn only when the file ends
//! before the length its header gives: that frame never happened, its bytes
//! are copied to `<name>.torn-<seconds>`, and the file is truncated once
//! before the first append of a session. A frame that fits and fails its
//! check, or a frame header shorter than four bytes, is corruption: the file
//! is renamed to `<name>.corrupt-<seconds>` (never deleted), a fresh journal
//! starts, the jobs it recorded come back as outcome unknown with the journal
//! preserved, and [`OutputWorker::journal_notice`] carries the one notice.
//! Anything else that does not read is a refusal: spool jobs are refused, the
//! file is left alone, and file output keeps working.

// The binary uses only the production constructor; the seams serve `tests/`.
#![allow(dead_code)]

use std::collections::{BTreeMap, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::num::NonZeroU32;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use fotella_catalog::import::{frame_payload, CHECK_LEN};
use fotella_core::durable::{
    file_key, flush_file, stat_source, sweep_output_stages, sync_dir, Durability,
    PublishCheckpoint, PublishFault, SourceStat, UncachedReader, PUBLISH_SCRATCH_BYTES,
};
use fotella_core::output::{OutputJobId, OutputJobState, OutputProgress};
use fotella_core::platform_capability::{
    CapabilityReport, CapabilityStatus, PrintOutcome, PrintSpool,
};
use fotella_core::{rename_no_replace, CancelToken, MemoryGovernor, MemoryKind};
use fotella_image::{probe_source_file, DeclaredColour, SourceColour, SourceFamily};
use fotella_print::collage::layout_collage;
use fotella_print::layout::{
    check_document, layout_template, page_px, LayoutDocument, BAND_ROWS, MAX_COLLAGE_INPUTS,
};
use fotella_print::spool::windows::{BandSource, Gdi, RasterJob, RasterPage};
use fotella_print::spool::{SpoolAttempt, SpoolLookup, SpoolRequest, SpoolRunner};
use fotella_print::{
    plan_document, write_pdf_observed, write_raster_observed, BandComposer, OutputError,
    OutputObserver, OutputSource, OutputSources, OutputStage, OutputTarget,
};
use fotella_ui::print_view::{
    DuplicateRiskAccepted, OutputContent, OutputJobView, OutputOutcome, OutputRequest,
    OutputSurface, SpoolAvailability,
};

use crate::sidecar::FOTELLA_SIDECAR;

/// `OutputError::SpoolFailed`'s token, for an outcome the journal restores.
const SPOOL_FAILED: &str = "spool_failed";

/// The journal's file name, in the directory that holds `library.sqlite`.
pub const JOURNAL_FILE: &str = "output-journal.fojl";
/// Where spool artifacts live, under the journal directory.
pub const ARTIFACT_DIR: &str = "output-artifacts";

const JOURNAL_MAGIC: &[u8; 7] = b"FOTOUTJ";
const JOURNAL_VERSION: u8 = 1;
const HEADER_LEN: usize = 8;
const MAX_RECORD: usize = 1 << 20;

const SUBMIT_DEADLINE: Duration = Duration::from_secs(60);
const LOOKUP_DEADLINE: Duration = Duration::from_secs(15);
/// The band route renders inside the call, so its deadline covers a whole job.
const RASTER_SUBMIT_DEADLINE: Duration = Duration::from_secs(30 * 60);

/// Discovery, injected. Blocking and bounded.
pub type Discover = Arc<dyn Fn() -> SpoolAvailability + Send + Sync>;

/// Test seam: reach into a job without changing the worker.
#[doc(hidden)]
pub trait OutputHook: Send + Sync {
    /// The observer for one job. Blocking in it holds the job at that stage.
    /// It runs off the table lock, so `jobs()` and `cancel` still answer.
    fn observer(&self, _id: OutputJobId) -> Option<Box<dyn OutputObserver>> {
        None
    }
    /// Runs in `submitting`, before the final hash check and the intent.
    fn before_intent(&self, _id: OutputJobId) {}
    /// Runs after the intent is synced and before the spooler is called.
    fn after_intent(&self, _id: OutputJobId) {}
    /// The fault the next journal append takes.
    fn journal_fault(&self) -> Option<JournalFault> {
        None
    }
}

/// Test seam: how a journal append fails.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JournalFault {
    /// Half the frame reaches the file, then the write fails.
    ShortWrite,
    /// The whole frame reaches the file, then the sync fails.
    SyncFails,
    /// A short write whose repair fails too.
    RepairFails,
}

/// The spool route that takes bands rather than a file (`spool/windows.rs`).
/// Generic over nothing, so a fake `Gdi` runs it on every OS.
pub trait RasterSubmit: Send + Sync {
    fn submit_raster(&self, job: RasterJob, deadline: Duration) -> SpoolAttempt;
}

/// [`RasterSubmit`] over any [`Gdi`].
pub struct GdiRaster<G: Gdi>(pub Arc<G>);

impl<G: Gdi> RasterSubmit for GdiRaster<G> {
    fn submit_raster(&self, job: RasterJob, deadline: Duration) -> SpoolAttempt {
        fotella_print::spool::windows::submit(self.0.clone(), job, deadline)
    }
}

/// [`SpoolRunner`] for the band route: lookup through [`Gdi`]. The route never
/// calls `submit`, because a Windows job is bands and not a file.
pub struct GdiLookupRunner<G: Gdi>(pub Arc<G>);

impl<G: Gdi> SpoolRunner for GdiLookupRunner<G> {
    fn submit(&self, _job: &SpoolRequest, _deadline: Duration) -> SpoolAttempt {
        SpoolAttempt::Refused {
            reason: "this spooler takes bands, not a file".into(),
        }
    }
    fn lookup(&self, queue: &str, nonce: &str, deadline: Duration) -> SpoolLookup {
        fotella_print::spool::windows::lookup(
            self.0.clone(),
            queue.to_owned(),
            nonce.to_owned(),
            deadline,
        )
    }
}

/// Everything construction takes.
pub struct OutputWorkerOptions {
    pub runner: Arc<dyn SpoolRunner>,
    pub discovery: Discover,
    /// The directory of `library.sqlite`.
    pub journal_dir: PathBuf,
    pub governor: MemoryGovernor,
    #[doc(hidden)]
    pub hook: Option<Arc<dyn OutputHook>>,
    /// When present, spool jobs take the band route.
    pub raster: Option<Arc<dyn RasterSubmit>>,
    pub submit_deadline: Duration,
    pub lookup_deadline: Duration,
    /// Test seam: the band route's `lpszOutput`, for a virtual queue that
    /// writes a file. `None` in production.
    #[doc(hidden)]
    pub raster_output: Option<String>,
}

/// Map a discovery report to what the modal needs. An unavailable report has
/// lost its `PrintOutcome`, so its state is the literal `unavailable`.
pub fn availability_from(report: CapabilityReport<PrintSpool>) -> SpoolAvailability {
    match report.status {
        CapabilityStatus::Available(spool) => match spool.outcome {
            PrintOutcome::Reachable {
                destinations,
                default,
            } => SpoolAvailability::Reachable {
                destinations,
                default,
            },
            other => SpoolAvailability::NotReachable {
                state: other.key().to_owned(),
                reason: match &other {
                    PrintOutcome::ReachableNoDestinations => {
                        "The print system lists no printers".to_owned()
                    }
                    PrintOutcome::MissingClient { detail, .. } => detail.clone(),
                    o => format!("{o:?}"),
                },
            },
        },
        CapabilityStatus::Unavailable(u) => SpoolAvailability::NotReachable {
            state: "unavailable".to_owned(),
            reason: u.detail,
        },
    }
}

// ------------------------------------------------------------------ journal

#[derive(Clone, Debug, PartialEq, Eq)]
struct Intent {
    id: u64,
    retry_of: Option<u64>,
    copies: u32,
    utc_secs: i64,
    queue: String,
    nonce: String,
    title: String,
    label: String,
    /// Empty on the band route, which has no file.
    artifact: String,
    artifact_hash: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Resolution {
    Acknowledged {
        job_id: String,
    },
    Refused {
        reason: String,
    },
    SourceChanged {
        path: String,
    },
    Unknown {
        reason: String,
    },
    /// A lookup found the job, and the spooler says it was cancelled or
    /// aborted.
    SpoolerEnded {
        reason: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Record {
    Intent(Intent),
    Outcome {
        id: u64,
        utc_secs: i64,
        resolution: Resolution,
    },
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    out.extend_from_slice(&(s.len() as u32).to_le_bytes());
    out.extend_from_slice(s.as_bytes());
}

fn encode(record: &Record) -> Vec<u8> {
    let mut out = Vec::new();
    match record {
        Record::Intent(i) => {
            out.push(1);
            out.extend_from_slice(&i.id.to_le_bytes());
            out.extend_from_slice(&i.retry_of.unwrap_or(0).to_le_bytes());
            out.extend_from_slice(&i.copies.to_le_bytes());
            out.extend_from_slice(&i.utc_secs.to_le_bytes());
            out.extend_from_slice(&i.artifact_hash);
            for s in [&i.queue, &i.nonce, &i.title, &i.label, &i.artifact] {
                put_str(&mut out, s);
            }
        }
        Record::Outcome {
            id,
            utc_secs,
            resolution,
        } => {
            out.push(2);
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&utc_secs.to_le_bytes());
            let (kind, text) = match resolution {
                Resolution::Acknowledged { job_id } => (1u8, job_id),
                Resolution::Refused { reason } => (2, reason),
                Resolution::SourceChanged { path } => (3, path),
                Resolution::Unknown { reason } => (4, reason),
                Resolution::SpoolerEnded { reason } => (5, reason),
            };
            out.push(kind);
            put_str(&mut out, text);
        }
    }
    out
}

struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.0.len() < n {
            return None;
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Some(a)
    }
    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn i64(&mut self) -> Option<i64> {
        Some(i64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn string(&mut self) -> Option<String> {
        let n = self.u32()? as usize;
        String::from_utf8(self.take(n)?.to_vec()).ok()
    }
}

fn decode(payload: &[u8]) -> Option<Record> {
    let mut c = Cursor(payload);
    let record = match c.u8()? {
        1 => {
            let id = c.u64()?;
            let retry_of = Some(c.u64()?).filter(|v| *v != 0);
            let copies = c.u32()?;
            let utc_secs = c.i64()?;
            let artifact_hash: [u8; 32] = c.take(32)?.try_into().ok()?;
            Record::Intent(Intent {
                id,
                retry_of,
                copies,
                utc_secs,
                artifact_hash,
                queue: c.string()?,
                nonce: c.string()?,
                title: c.string()?,
                label: c.string()?,
                artifact: c.string()?,
            })
        }
        2 => {
            let id = c.u64()?;
            let utc_secs = c.i64()?;
            let kind = c.u8()?;
            let text = c.string()?;
            let resolution = match kind {
                1 => Resolution::Acknowledged { job_id: text },
                2 => Resolution::Refused { reason: text },
                3 => Resolution::SourceChanged { path: text },
                4 => Resolution::Unknown { reason: text },
                5 => Resolution::SpoolerEnded { reason: text },
                _ => return None,
            };
            Record::Outcome {
                id,
                utc_secs,
                resolution,
            }
        }
        _ => return None,
    };
    c.0.is_empty().then_some(record)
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
enum Parsed {
    /// Every frame checks. `valid_len` ends the last whole frame; anything
    /// after it is a torn append.
    Clean { records: Vec<Record>, valid_len: u64 },
    /// A frame fails its check, or a frame header is short. `records` holds
    /// every frame that still checks, before and after the bad one.
    Corrupt {
        records: Vec<Record>,
        corrupt: JournalCorrupt,
    },
}

/// The length field of the frame at the start of `rest`, if four bytes are
/// there.
fn frame_len_field(rest: &[u8]) -> Option<usize> {
    let field: [u8; 4] = rest.get(..4)?.try_into().ok()?;
    Some(u32::from_le_bytes(field) as usize)
}

/// The frames after a corrupt one that still check. Stops at the first frame
/// that does not, since its length cannot be trusted to find the next.
fn salvage_after(bytes: &[u8], mut at: usize, records: &mut Vec<Record>) {
    while let Some(len) = bytes.get(at..).and_then(frame_len_field) {
        if len > MAX_RECORD {
            return;
        }
        let frame_len = 4 + len + CHECK_LEN;
        let Some(frame) = bytes.get(at..at + frame_len) else {
            return;
        };
        let payload = &frame[4..4 + len];
        if frame_payload(payload) != frame {
            return;
        }
        let Some(record) = decode(payload) else {
            return;
        };
        records.push(record);
        at += frame_len;
    }
}

/// The records of a journal's bytes. A frame is torn only when the file ends
/// before the length its header gives. A frame that fits and does not check
/// is corrupt, last or not.
fn parse_journal(bytes: &[u8]) -> Result<Parsed, String> {
    if bytes.len() < HEADER_LEN {
        // A torn creation. Only a prefix of the header can be here.
        let mut full = JOURNAL_MAGIC.to_vec();
        full.push(JOURNAL_VERSION);
        if !full.starts_with(bytes) {
            return Err("the output journal has a bad header".into());
        }
        return Ok(Parsed::Clean {
            records: Vec::new(),
            valid_len: 0,
        });
    }
    if &bytes[..7] != JOURNAL_MAGIC {
        return Err("this file is not an output journal".into());
    }
    if bytes[7] != JOURNAL_VERSION {
        return Err(format!(
            "the output journal has version {}, this build reads {JOURNAL_VERSION}",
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
            return Err(format!("the output journal is corrupt at byte {at}"));
        }
        let frame_len = 4 + len + CHECK_LEN;
        if rest.len() < frame_len {
            break; // Torn body.
        }
        let frame = &rest[..frame_len];
        let payload = &frame[4..4 + len];
        if frame_payload(payload) != frame {
            salvage_after(bytes, at + frame_len, &mut records);
            return Ok(Parsed::Corrupt {
                records,
                corrupt: JournalCorrupt {
                    at: at as u64,
                    kind: CorruptKind::ChecksumMismatch,
                },
            });
        }
        let record = decode(payload)
            .ok_or_else(|| format!("the output journal has a bad record at byte {at}"))?;
        records.push(record);
        at += frame_len;
    }
    Ok(Parsed::Clean {
        records,
        valid_len: at as u64,
    })
}

/// `<file name>.<tag>-<unix seconds>` beside `path`, with a counter when that
/// name is taken, so nothing already kept is replaced.
fn kept_path(path: &Path, tag: &str) -> PathBuf {
    let name = path
        .file_name()
        .map_or_else(|| JOURNAL_FILE.to_owned(), |n| n.to_string_lossy().into_owned());
    let stem = format!("{name}.{tag}-{}", now_secs());
    let mut candidate = path.with_file_name(&stem);
    let mut n = 1u32;
    while candidate.symlink_metadata().is_ok() {
        candidate = path.with_file_name(format!("{stem}-{n}"));
        n += 1;
    }
    candidate
}

/// Copy the bytes after `from` to a new `.torn-<seconds>` file and sync it,
/// so a truncation never drops bytes that no one can read again. A length
/// field with a flipped bit looks the same as a torn append, and this copy is
/// what keeps that case recoverable.
fn keep_torn_tail(path: &Path, from: u64) -> io::Result<PathBuf> {
    let bytes = fs::read(path)?;
    let tail = bytes.get(from as usize..).unwrap_or_default();
    let kept = kept_path(path, "torn");
    let mut file = OpenOptions::new().write(true).create_new(true).open(&kept)?;
    file.write_all(tail)?;
    flush_file(&file)?;
    if let Some(parent) = path.parent() {
        sync_dir(parent)?;
    }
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

/// The one library-visible notice a corrupt journal leaves for this session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalNotice {
    pub corrupt: JournalCorrupt,
    /// Where the corrupt journal now is. It is never deleted.
    pub preserved: PathBuf,
    /// The text the library shows.
    pub message: String,
}

impl JournalNotice {
    fn new(corrupt: JournalCorrupt, preserved: PathBuf) -> JournalNotice {
        let what = match corrupt.kind {
            CorruptKind::ChecksumMismatch => "a record that fails its check",
            CorruptKind::ShortHeader => "a record header cut short",
        };
        let message = format!(
            "The print journal had {what} at byte {}. It was kept at {} and a new journal was \
             started. Print jobs it recorded are shown as outcome unknown, journal preserved. \
             Check the printer's queue before you print any of them again.",
            corrupt.at,
            preserved.display()
        );
        JournalNotice {
            corrupt,
            preserved,
            message,
        }
    }
}

struct AppendFailure {
    error: io::Error,
    /// The file could not go back to its valid length.
    unrepaired: Option<io::Error>,
}

struct Journal {
    path: PathBuf,
    file: Option<File>,
    valid_len: u64,
}

impl Journal {
    /// The journal under `dir` and its records. A corrupt journal is renamed
    /// to `<name>.corrupt-<seconds>`, never deleted or truncated, and a fresh
    /// journal takes its place; the records that still check come back with
    /// the [`JournalNotice`]. If the rename fails, the journal is refused and
    /// left as it is.
    fn open(dir: &Path) -> Result<(Journal, Vec<Record>, Option<JournalNotice>), String> {
        let path = dir.join(JOURNAL_FILE);
        let parsed = match fs::read(&path) {
            Ok(bytes) => parse_journal(&bytes)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Parsed::Clean {
                records: Vec::new(),
                valid_len: 0,
            },
            Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
        };
        let (records, valid_len, notice) = match parsed {
            Parsed::Clean { records, valid_len } => (records, valid_len, None),
            Parsed::Corrupt { records, corrupt } => {
                let preserved = kept_path(&path, "corrupt");
                rename_no_replace(&path, &preserved)
                    .and_then(|()| sync_dir(dir))
                    .map_err(|e| {
                        format!(
                            "the output journal is corrupt at byte {} and could not be set \
                             aside: {e}",
                            corrupt.at
                        )
                    })?;
                let notice = JournalNotice::new(corrupt, preserved);
                let mut fresh = Journal {
                    path,
                    file: None,
                    valid_len: 0,
                };
                let records = fresh.carry_forward(records, &notice).map_err(|e| {
                    format!(
                        "the output journal was corrupt and is kept at {}, but the new journal \
                         could not be written: {e}",
                        notice.preserved.display()
                    )
                })?;
                return Ok((fresh, records, Some(notice)));
            }
        };
        Ok((
            Journal {
                path,
                file: None,
                valid_len,
            },
            records,
            notice,
        ))
    }

    /// Write the records that still check into this fresh journal, and mark
    /// every job they leave unresolved as outcome unknown, journal preserved,
    /// so the jobs stay listed after a restart. Returns what was written.
    fn carry_forward(
        &mut self,
        salvaged: Vec<Record>,
        notice: &JournalNotice,
    ) -> io::Result<Vec<Record>> {
        let mut last: BTreeMap<u64, Option<&Resolution>> = BTreeMap::new();
        for record in &salvaged {
            if let Record::Intent(i) = record {
                last.insert(i.id, None);
            }
        }
        for record in &salvaged {
            if let Record::Outcome { id, resolution, .. } = record {
                if let Some(slot) = last.get_mut(id) {
                    *slot = Some(resolution);
                }
            }
        }
        let reason = format!(
            "outcome unknown, journal preserved at {}",
            notice.preserved.display()
        );
        let marks: Vec<Record> = last
            .into_iter()
            .filter(|(_, r)| matches!(r, None | Some(Resolution::Unknown { .. })))
            .map(|(id, _)| Record::Outcome {
                id,
                utc_secs: now_secs(),
                resolution: Resolution::Unknown {
                    reason: reason.clone(),
                },
            })
            .collect();
        let mut written = salvaged;
        written.extend(marks);
        for record in &written {
            self.append(record, None).map_err(|f| f.error)?;
        }
        Ok(written)
    }

    fn handle(&mut self) -> io::Result<&mut File> {
        if self.file.is_none() {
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
                let mut header = JOURNAL_MAGIC.to_vec();
                header.push(JOURNAL_VERSION);
                file.write_all(&header)?;
                flush_file(&file)?;
                if let Some(parent) = self.path.parent() {
                    sync_dir(parent)?;
                }
                self.valid_len = HEADER_LEN as u64;
            }
            self.file = Some(file);
        }
        Ok(self.file.as_mut().expect("the handle was just opened"))
    }

    /// One `write` and one sync. On failure the record counts as not written
    /// and the file goes back to its valid length, because a later record
    /// after leftover bytes would make the whole journal unreadable.
    fn append(
        &mut self,
        record: &Record,
        fault: Option<JournalFault>,
    ) -> Result<(), AppendFailure> {
        let frame = frame_payload(&encode(record));
        // The first append writes the header, so the valid length is read after.
        self.handle().map_err(|e| AppendFailure {
            error: e,
            unrepaired: None,
        })?;
        let valid_len = self.valid_len;
        let path = self.path.clone();
        let file = self.file.as_mut().expect("the handle was just opened");
        let injected = || io::Error::other("injected journal fault");
        let written = match fault {
            Some(JournalFault::ShortWrite | JournalFault::RepairFails) => file
                .write_all(&frame[..frame.len() / 2])
                .and_then(|()| Err(injected())),
            Some(JournalFault::SyncFails) => file.write_all(&frame).and_then(|()| Err(injected())),
            None => file.write_all(&frame).and_then(|()| flush_file(file)),
        };
        if let Err(error) = written {
            let repaired = if fault == Some(JournalFault::RepairFails) {
                Err(injected())
            } else {
                truncate_to(&path, valid_len)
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

// ------------------------------------------------------------------ the table

struct Work {
    doc: LayoutDocument,
    sources: OutputSources,
    target: OutputTarget,
}

#[derive(Clone)]
struct SpoolInfo {
    queue: String,
    title: String,
    copies: NonZeroU32,
    nonce: String,
    artifact: Option<PathBuf>,
    artifact_hash: [u8; 32],
}

struct Job {
    id: u64,
    label: String,
    state: &'static str,
    progress: Option<OutputProgress>,
    outcome: Option<OutputOutcome>,
    cancellable: bool,
    cancel: CancelToken,
    work: Option<Arc<Work>>,
    spool: Option<SpoolInfo>,
    retry_of: Option<u64>,
    /// A retry of this job already exists.
    retried: bool,
    /// The intent is on disk, so a failure from here on cannot say "nothing
    /// printed".
    intent_recorded: bool,
}

#[derive(Default)]
struct Table {
    jobs: Vec<Job>,
    queue: VecDeque<u64>,
    next_id: u64,
}

impl Table {
    fn job(&mut self, id: u64) -> Option<&mut Job> {
        self.jobs.iter_mut().find(|j| j.id == id)
    }

    /// What a job's terminal outcome releases. A retry that ended before its
    /// intent sent nothing, so the original keeps its one retry. An artifact
    /// goes once no job can read it again: none is running, and no `unknown`
    /// job can still be retried. A worker the runner left behind at its
    /// deadline is not visible here; if it loses the file, that job stays
    /// `unknown`.
    fn settle(&mut self, id: u64) {
        let Some(job) = self.job(id).filter(|j| j.outcome.is_some()) else {
            return;
        };
        let artifact = job.spool.as_ref().and_then(|s| s.artifact.clone());
        if let (Some(original), false) = (job.retry_of, job.intent_recorded) {
            if let Some(original) = self.job(original) {
                original.retried = false;
            }
        }
        let Some(path) = artifact else { return };
        let needed = self.jobs.iter().any(|j| {
            j.spool.as_ref().and_then(|s| s.artifact.as_ref()) == Some(&path)
                && match &j.outcome {
                    None => true,
                    Some(OutputOutcome::Unknown { .. }) => !j.retried,
                    Some(_) => false,
                }
        });
        if !needed {
            let _ = fs::remove_file(&path);
        }
    }
}

type T = OutputJobState<(), ()>;

struct Inner {
    table: Mutex<Table>,
    wake: Condvar,
    journal: Mutex<Result<Journal, String>>,
    /// Set once, at open, when the journal was corrupt and set aside.
    notice: Option<JournalNotice>,
    closed: AtomicBool,
    runner: Arc<dyn SpoolRunner>,
    discovery: Discover,
    artifact_dir: PathBuf,
    governor: MemoryGovernor,
    hook: Option<Arc<dyn OutputHook>>,
    raster: Option<Arc<dyn RasterSubmit>>,
    submit_deadline: Duration,
    lookup_deadline: Duration,
    raster_output: Option<String>,
}

/// The application's output worker.
pub struct OutputWorker {
    inner: Arc<Inner>,
}

impl OutputWorker {
    /// A worker over injected seams. `journal_dir` is the directory of
    /// `library.sqlite`. `hook` is a test seam; pass `None` in production.
    pub fn new(
        runner: Arc<dyn SpoolRunner>,
        discovery: Discover,
        journal_dir: &Path,
        governor: MemoryGovernor,
        hook: Option<Arc<dyn OutputHook>>,
    ) -> OutputWorker {
        Self::with_options(OutputWorkerOptions {
            runner,
            discovery,
            journal_dir: journal_dir.to_path_buf(),
            governor,
            hook,
            raster: None,
            submit_deadline: SUBMIT_DEADLINE,
            lookup_deadline: LOOKUP_DEADLINE,
            raster_output: None,
        })
    }

    /// The real runner and `probe_print_spool` discovery for this OS.
    #[cfg(unix)]
    pub fn production(journal_dir: &Path, governor: MemoryGovernor) -> OutputWorker {
        Self::new(
            Arc::new(fotella_print::spool::unix::CupsRunner::default()),
            Arc::new(|| availability_from(fotella_core::platform_capability::probe_print_spool())),
            journal_dir,
            governor,
            None,
        )
    }

    /// The real runner and `probe_print_spool` discovery for this OS.
    #[cfg(windows)]
    pub fn production(journal_dir: &Path, governor: MemoryGovernor) -> OutputWorker {
        Self::production_with_raster_output(journal_dir, governor, None)
    }

    /// Test seam: [`Self::production`], with the band route's `lpszOutput`.
    #[cfg(windows)]
    #[doc(hidden)]
    pub fn production_with_raster_output(
        journal_dir: &Path,
        governor: MemoryGovernor,
        raster_output: Option<String>,
    ) -> OutputWorker {
        use fotella_print::spool::windows::SystemGdi;
        let gdi = Arc::new(SystemGdi);
        Self::with_options(OutputWorkerOptions {
            runner: Arc::new(GdiLookupRunner(gdi.clone())),
            discovery: Arc::new(|| {
                availability_from(fotella_core::platform_capability::probe_print_spool())
            }),
            journal_dir: journal_dir.to_path_buf(),
            governor,
            hook: None,
            raster: Some(Arc::new(GdiRaster(gdi))),
            submit_deadline: SUBMIT_DEADLINE,
            lookup_deadline: LOOKUP_DEADLINE,
            raster_output,
        })
    }

    /// Every seam, including the band route and the deadlines.
    pub fn with_options(options: OutputWorkerOptions) -> OutputWorker {
        let artifact_dir = options.journal_dir.join(ARTIFACT_DIR);
        let mut table = Table {
            next_id: 1,
            ..Table::default()
        };
        let mut notice = None;
        let journal = fs::create_dir_all(&options.journal_dir)
            .map_err(|e| format!("cannot create {}: {e}", options.journal_dir.display()))
            .and_then(|()| Journal::open(&options.journal_dir))
            .map(|(journal, records, found)| {
                restore(&mut table, &records, &artifact_dir);
                notice = found;
                journal
            });
        let inner = Arc::new(Inner {
            table: Mutex::new(table),
            wake: Condvar::new(),
            journal: Mutex::new(journal),
            notice,
            closed: AtomicBool::new(false),
            runner: options.runner,
            discovery: options.discovery,
            artifact_dir,
            governor: options.governor,
            hook: options.hook,
            raster: options.raster,
            submit_deadline: options.submit_deadline,
            lookup_deadline: options.lookup_deadline,
            raster_output: options.raster_output,
        });
        let thread = inner.clone();
        std::thread::Builder::new()
            .name("fotella-output".into())
            .spawn(move || thread.run())
            .expect("the output worker thread starts");
        OutputWorker { inner }
    }

    /// Why the journal cannot be used, when it cannot. Spool jobs are refused
    /// then, and file output still works.
    pub fn journal_error(&self) -> Option<String> {
        lock(&self.inner.journal).as_ref().err().cloned()
    }

    /// The one notice a corrupt journal leaves: what was wrong, where the
    /// file was kept, and what the library shows. `None` when the journal
    /// opened clean.
    pub fn journal_notice(&self) -> Option<JournalNotice> {
        self.inner.notice.clone()
    }

    /// The journal's path under `dir`.
    pub fn journal_path(dir: &Path) -> PathBuf {
        dir.join(JOURNAL_FILE)
    }
}

/// A process that dies does not finish its job. Dropping the worker behaves
/// the same: a job in flight writes nothing further, so what the journal says
/// is what a crash would have left.
impl Drop for OutputWorker {
    fn drop(&mut self) {
        self.inner.closed.store(true, Ordering::SeqCst);
        self.inner.wake.notify_all();
    }
}

fn lock<V>(m: &Mutex<V>) -> MutexGuard<'_, V> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Rebuild the table from the journal. Only unresolved intents become jobs.
/// Nothing here submits anything.
fn restore(table: &mut Table, records: &[Record], artifact_dir: &Path) {
    let mut intents: BTreeMap<u64, &Intent> = BTreeMap::new();
    let mut last: BTreeMap<u64, &Resolution> = BTreeMap::new();
    for record in records {
        match record {
            Record::Intent(i) => {
                intents.insert(i.id, i);
            }
            Record::Outcome { id, resolution, .. } => {
                last.insert(*id, resolution);
            }
        }
    }
    let retried: Vec<u64> = intents.values().filter_map(|i| i.retry_of).collect();
    let mut keep: Vec<&str> = Vec::new();
    let mut resolved: Vec<&str> = Vec::new();
    for intent in intents.values() {
        table.next_id = table.next_id.max(intent.id + 1);
        let was_retried = retried.contains(&intent.id);
        let unknown = |reason: String| {
            (
                T::Unknown {
                    reason: String::new(),
                }
                .token(),
                OutputOutcome::Unknown {
                    queue: intent.queue.clone(),
                    nonce: intent.nonce.clone(),
                    reason,
                },
            )
        };
        let (state, outcome) = match last.get(&intent.id) {
            None => unknown("Fotella stopped before the result of this job was known".to_owned()),
            Some(Resolution::Unknown { reason }) => unknown(reason.clone()),
            // Shown as itself: the job did not print, and a restart must not
            // lose that.
            Some(Resolution::SpoolerEnded { reason }) => (
                T::Failed(()).token(),
                OutputOutcome::Failed {
                    token: SPOOL_FAILED.to_owned(),
                    message: reason.clone(),
                },
            ),
            Some(_) => {
                resolved.push(&intent.artifact);
                continue;
            }
        };
        // Only a job that can still be retried needs its artifact.
        if matches!(outcome, OutputOutcome::Unknown { .. }) && !was_retried {
            keep.push(&intent.artifact);
        } else {
            resolved.push(&intent.artifact);
        }
        table.jobs.push(Job {
            id: intent.id,
            label: intent.label.clone(),
            state,
            progress: None,
            outcome: Some(outcome),
            cancellable: false,
            cancel: CancelToken::new(),
            work: None,
            spool: Some(SpoolInfo {
                queue: intent.queue.clone(),
                title: intent.title.clone(),
                copies: NonZeroU32::new(intent.copies).unwrap_or(NonZeroU32::MIN),
                nonce: intent.nonce.clone(),
                artifact: (!intent.artifact.is_empty()).then(|| PathBuf::from(&intent.artifact)),
                artifact_hash: intent.artifact_hash,
            }),
            retry_of: intent.retry_of,
            retried: was_retried,
            intent_recorded: true,
        });
    }
    // No submit of this process can be reading yet. Remove only what the
    // journal names as resolved and no unresolved job still names. An artifact
    // the journal does not name is left, since its age proves nothing.
    for path in resolved {
        if !path.is_empty() && !keep.contains(&path) {
            let _ = fs::remove_file(path);
        }
    }
    if artifact_dir.is_dir() {
        let _ = sweep_output_stages(artifact_dir);
    }
}

// ------------------------------------------------------------------ capture

fn hash_file(path: &Path, governor: &MemoryGovernor) -> Result<[u8; 32], String> {
    let _lease = governor
        .try_acquire(MemoryKind::CpuScratch, PUBLISH_SCRATCH_BYTES)
        .map_err(|e| format!("no memory to read {}: {e}", path.display()))?;
    let scratch = vec![0u8; PUBLISH_SCRATCH_BYTES as usize];
    let mut reader = UncachedReader::open(path, scratch)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let (_, hash) = reader
        .len_and_blake3()
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    Ok(hash)
}

fn capture_stat(path: &Path) -> Result<SourceStat, String> {
    stat_source(path).map_err(|e| format!("cannot read {}: {e}", path.display()))
}

/// The whole `.fotella.ini` beside `path`. No file means identity.
fn capture_edit_record(path: &Path) -> Result<Vec<u8>, String> {
    let sidecar = path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(FOTELLA_SIDECAR);
    crate::sidecar::read_optional(&sidecar).map(Option::unwrap_or_default)
}

fn capture_source(path: &Path, governor: &MemoryGovernor) -> Result<OutputSource, String> {
    let stat = capture_stat(path)?;
    let key = file_key(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let content_hash = hash_file(path, governor)?;
    // A file that moved under the hash has no single captured version.
    if capture_stat(path)? != stat {
        return Err(format!("{} changed while it was read", path.display()));
    }
    let edit_record = capture_edit_record(path)?;
    let facts = probe_source_file(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let colour = match facts.colour {
        DeclaredColour::Refused(reason) => {
            return Err(format!("{}: {reason}", path.display()));
        }
        _ if facts.family == SourceFamily::Raw => SourceColour::CameraMatrix,
        DeclaredColour::Embedded(info) => SourceColour::Embedded(info),
        DeclaredColour::None => SourceColour::AssumedSrgb,
    };
    Ok(OutputSource {
        path: path.to_path_buf(),
        content_hash,
        stat,
        file_key: key,
        edit_record,
        // The composer reads nothing from this field and no encoding is frozen.
        metadata: Vec::new(),
        colour,
    })
}

fn label_of(request: &OutputRequest) -> String {
    let n = request.sources.len();
    let kind = match request.content {
        OutputContent::Print(_) => "Print",
        OutputContent::Collage(_) => "Collage",
    };
    match &request.target {
        OutputTarget::PdfFile { path } | OutputTarget::RasterFile { path, .. } => {
            let name = path
                .file_name()
                .map_or_else(|| path.display().to_string(), |s| s.display().to_string());
            format!("{kind} of {n} to {name}")
        }
        OutputTarget::PrintSpool { queue, .. } => format!("{kind} of {n} to {queue}"),
    }
}

fn new_nonce(id: u64) -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!(
        "fotella-{id}-{:x}-{nanos:x}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

fn message_of(e: &str) -> OutputOutcome {
    OutputOutcome::Failed {
        token: "io".into(),
        message: e.to_owned(),
    }
}

// ------------------------------------------------------------------ the thread

/// Maps writer stages to job states, off the table lock.
struct Watch<'a> {
    inner: &'a Inner,
    id: u64,
    /// The job ends at the file. A spool artifact's rename ends nothing.
    to_file: bool,
    /// `export_tiled` takes no token, so publishing cannot promise a cancel.
    raster: bool,
    hooked: Option<Box<dyn OutputObserver>>,
}

impl OutputObserver for Watch<'_> {
    fn stage(&self, stage: OutputStage) {
        let (state, progress) = match stage {
            OutputStage::Reserving => (T::Reserving.token(), None),
            OutputStage::Rendering(p) => (T::Rendering(p).token(), Some(p)),
            OutputStage::Flushing => (T::Flushing.token(), None),
            OutputStage::Validating => (T::Validating.token(), None),
            OutputStage::Publishing => (T::Publishing.token(), None),
        };
        {
            let mut table = lock(&self.inner.table);
            if let Some(job) = table.job(self.id) {
                job.state = state;
                job.progress = progress;
                if self.raster && matches!(stage, OutputStage::Publishing) {
                    job.cancellable = false;
                }
            }
        }
        if let Some(h) = &self.hooked {
            h.stage(stage);
        }
    }

    fn validation_fault_permille(&self) -> Option<u32> {
        self.hooked
            .as_ref()
            .and_then(|h| h.validation_fault_permille())
    }

    fn publish_fault(&self, checkpoint: PublishCheckpoint) -> Option<PublishFault> {
        // From the last token check on, a cancel can lose to the rename.
        if self.to_file
            && matches!(
                checkpoint,
                PublishCheckpoint::BeforeRename | PublishCheckpoint::Renamed
            )
        {
            if let Some(job) = lock(&self.inner.table).job(self.id) {
                job.cancellable = false;
            }
        }
        self.hooked
            .as_ref()
            .and_then(|h| h.publish_fault(checkpoint))
    }
}

enum Commit {
    Go,
    Stop,
}

impl Inner {
    fn run(self: Arc<Self>) {
        loop {
            let id = {
                let mut table = lock(&self.table);
                loop {
                    if self.closed.load(Ordering::SeqCst) {
                        return;
                    }
                    match table.queue.pop_front() {
                        Some(id) => break id,
                        None => {
                            table = self.wake.wait(table).unwrap_or_else(|e| e.into_inner());
                        }
                    }
                }
            };
            if catch_unwind(AssertUnwindSafe(|| self.run_job(id))).is_err() {
                let mut table = lock(&self.table);
                if let Some(job) = table.job(id) {
                    if job.intent_recorded {
                        let (queue, nonce) = job
                            .spool
                            .as_ref()
                            .map(|s| (s.queue.clone(), s.nonce.clone()))
                            .unwrap_or_default();
                        Self::finish(
                            job,
                            OutputOutcome::Unknown {
                                queue,
                                nonce,
                                reason: "the output worker stopped during submission".into(),
                            },
                        );
                    } else {
                        Self::finish(job, message_of("the output worker stopped on this job"));
                    }
                }
                table.settle(id);
            }
        }
    }

    /// Set a terminal outcome, with its state token.
    fn finish(job: &mut Job, outcome: OutputOutcome) {
        job.state = match &outcome {
            OutputOutcome::Published { .. }
            | OutputOutcome::Unconfirmed { .. }
            | OutputOutcome::Spooled { .. } => T::Succeeded(()).token(),
            OutputOutcome::Unknown { .. } => T::Unknown {
                reason: String::new(),
            }
            .token(),
            OutputOutcome::Cancelled => T::Cancelled.token(),
            OutputOutcome::Failed { .. } => T::Failed(()).token(),
        };
        job.outcome = Some(outcome);
        job.progress = None;
        job.cancellable = false;
    }

    fn end(&self, id: u64, outcome: OutputOutcome) {
        if self.closed.load(Ordering::SeqCst) {
            return;
        }
        let mut table = lock(&self.table);
        if let Some(job) = table.job(id) {
            Self::finish(job, outcome);
        }
        table.settle(id);
    }

    fn end_error(&self, id: u64, e: OutputError) {
        let outcome = match e {
            OutputError::Cancelled => OutputOutcome::Cancelled,
            e => OutputOutcome::Failed {
                token: e.token().to_owned(),
                message: e.to_string(),
            },
        };
        self.end(id, outcome);
    }

    fn set_state(&self, id: u64, state: &'static str) {
        if let Some(job) = lock(&self.table).job(id) {
            job.state = state;
            job.progress = None;
        }
    }

    fn watch(&self, id: u64, to_file: bool, raster: bool) -> Watch<'_> {
        Watch {
            inner: self,
            id,
            to_file,
            raster,
            hooked: self.hook.as_ref().and_then(|h| h.observer(OutputJobId(id))),
        }
    }

    fn run_job(&self, id: u64) {
        let (work, spool, cancel, retry_of) = {
            let mut table = lock(&self.table);
            let Some(job) = table.job(id) else { return };
            (
                job.work.clone(),
                job.spool.clone(),
                job.cancel.clone(),
                job.retry_of,
            )
        };
        match (work, spool) {
            // A retry of a job whose artifact exists sends those same bytes.
            (_, Some(spool)) if retry_of.is_some() && spool.artifact.is_some() => {
                self.submit_file(id, &spool, None, &cancel);
            }
            (Some(work), Some(spool)) => match &self.raster {
                Some(raster) => self.run_raster_spool(id, &work, &spool, raster, &cancel),
                None => self.run_pdf_spool(id, &work, spool, &cancel),
            },
            (Some(work), None) => self.run_file(id, &work, &cancel),
            (None, _) => self.end(id, message_of("this job has nothing to run")),
        }
    }

    fn run_file(&self, id: u64, work: &Work, cancel: &CancelToken) {
        let report = match &work.target {
            OutputTarget::PdfFile { path } => write_pdf_observed(
                &work.doc,
                &work.sources,
                &self.governor,
                path,
                OutputJobId(id),
                cancel,
                &self.watch(id, true, false),
            ),
            OutputTarget::RasterFile { path, format } => {
                let watch = self.watch(id, true, true);
                watch.stage(OutputStage::Reserving);
                self.write_raster(work, path, *format, id, cancel, &watch)
            }
            OutputTarget::PrintSpool { .. } => {
                return self.end(id, message_of("a spool job reached the file route"));
            }
        };
        match report {
            Ok(report) => {
                let path = report.path.clone().unwrap_or_default();
                let outcome = match report.durability {
                    Some(Durability::Unconfirmed(reason)) => OutputOutcome::Unconfirmed {
                        path,
                        pages: report.pages_written,
                        reason,
                    },
                    _ => OutputOutcome::Published {
                        path,
                        pages: report.pages_written,
                    },
                };
                self.end(id, outcome);
            }
            Err(e) => self.end_error(id, e),
        }
    }

    fn write_raster(
        &self,
        work: &Work,
        path: &Path,
        format: fotella_export::ExportFormat,
        id: u64,
        cancel: &CancelToken,
        watch: &Watch<'_>,
    ) -> Result<fotella_print::OutputReport, OutputError> {
        let budget = self
            .governor
            .budget_bytes()
            .saturating_sub(fotella_image::tile_bytes(BAND_ROWS));
        let plan = plan_document(&work.doc, &work.sources, budget)?;
        let permit = self.governor.admit(plan.raster_request(format), cancel)?;
        write_raster_observed(
            &work.doc,
            &work.sources,
            &permit,
            path,
            format,
            OutputJobId(id),
            cancel,
            watch,
        )
    }

    fn run_pdf_spool(&self, id: u64, work: &Work, mut spool: SpoolInfo, cancel: &CancelToken) {
        if let Err(e) = fs::create_dir_all(&self.artifact_dir) {
            return self.end_error(id, OutputError::Io(format!("artifact folder: {e}")));
        }
        let artifact = self
            .artifact_dir
            .join(format!("job-{id}-{}.pdf", spool.nonce));
        let written = write_pdf_observed(
            &work.doc,
            &work.sources,
            &self.governor,
            &artifact,
            OutputJobId(id),
            cancel,
            &self.watch(id, false, false),
        );
        if let Err(e) = written {
            return self.end_error(id, e);
        }
        spool.artifact_hash = match hash_file(&artifact, &self.governor) {
            Ok(hash) => hash,
            Err(e) => {
                let _ = fs::remove_file(&artifact);
                return self.end_error(id, OutputError::Io(e));
            }
        };
        spool.artifact = Some(artifact);
        if let Some(job) = lock(&self.table).job(id) {
            job.spool = Some(spool.clone());
        }
        self.submit_file(id, &spool, Some(&work.sources), cancel);
    }

    /// Recompute every captured content hash (contract section 5).
    fn sources_unchanged(&self, sources: &OutputSources) -> Result<(), OutputError> {
        for source in &sources.0 {
            let hash = hash_file(&source.path, &self.governor).map_err(OutputError::Io)?;
            if hash != source.content_hash {
                return Err(OutputError::SourceChanged {
                    path: source.path.clone(),
                });
            }
        }
        Ok(())
    }

    /// The last cancel check and the intent. From `Go` on, a cancel promises
    /// nothing.
    fn commit_intent(
        &self,
        id: u64,
        spool: &SpoolInfo,
        cancel: &CancelToken,
        artifact: &str,
    ) -> Commit {
        let (label, retry_of) = {
            let mut table = lock(&self.table);
            if self.closed.load(Ordering::SeqCst) {
                return Commit::Stop;
            }
            let Some(job) = table.job(id) else {
                return Commit::Stop;
            };
            if cancel.is_cancelled() {
                Self::finish(job, OutputOutcome::Cancelled);
                table.settle(id);
                return Commit::Stop;
            }
            job.cancellable = false;
            (job.label.clone(), job.retry_of)
        };
        let intent = Record::Intent(Intent {
            id,
            retry_of,
            copies: spool.copies.get(),
            utc_secs: now_secs(),
            queue: spool.queue.clone(),
            nonce: spool.nonce.clone(),
            title: spool.title.clone(),
            label,
            artifact: artifact.to_owned(),
            artifact_hash: spool.artifact_hash,
        });
        if let Err(e) = self.append(&intent) {
            // Nothing reached the spooler, so this failure can say so.
            self.end_error(id, OutputError::Io(format!("the print journal: {e}")));
            return Commit::Stop;
        }
        if let Some(job) = lock(&self.table).job(id) {
            job.intent_recorded = true;
        }
        if let Some(hook) = &self.hook {
            hook.after_intent(OutputJobId(id));
        }
        Commit::Go
    }

    fn append(&self, record: &Record) -> Result<(), String> {
        let fault = self.hook.as_ref().and_then(|h| h.journal_fault());
        let mut journal = lock(&self.journal);
        let failure = match &mut *journal {
            Ok(open) => match open.append(record, fault) {
                Ok(()) => return Ok(()),
                Err(failure) => failure,
            },
            Err(e) => return Err(e.clone()),
        };
        let message = failure.error.to_string();
        // Unknown bytes may follow the valid records, so nothing more goes in.
        if let Some(e) = failure.unrepaired {
            *journal = Err(format!(
                "the output journal could not be repaired after a failed write ({message}): {e}"
            ));
        }
        Err(message)
    }

    /// Record a resolution. A failed outcome write leaves the job `unknown`
    /// after a restart, which is the conservative side.
    fn record_outcome(&self, id: u64, resolution: Resolution) {
        if self.closed.load(Ordering::SeqCst) {
            return;
        }
        let record = Record::Outcome {
            id,
            utc_secs: now_secs(),
            resolution,
        };
        if let Err(e) = self.append(&record) {
            eprintln!("output job {id}: the outcome was not journalled: {e}");
        }
    }

    /// Unix order, contract 5 and 8: hash, cancel, intent, submit, outcome.
    /// A retry (`sources` is `None`) checks the artifact's bytes instead.
    fn submit_file(
        &self,
        id: u64,
        spool: &SpoolInfo,
        sources: Option<&OutputSources>,
        cancel: &CancelToken,
    ) {
        let artifact = spool.artifact.clone().unwrap_or_default();
        let is_retry = sources.is_none();
        // A retry shares the artifact with the job it retries, whose submit
        // may still be reading it, so only a first attempt removes it.
        let drop_artifact = || {
            if !is_retry {
                let _ = fs::remove_file(&artifact);
            }
        };
        self.set_state(id, T::Submitting.token());
        if let Some(hook) = &self.hook {
            hook.before_intent(OutputJobId(id));
        }
        let checked = match sources {
            Some(sources) => self.sources_unchanged(sources),
            None => match hash_file(&artifact, &self.governor) {
                Ok(hash) if hash == spool.artifact_hash => Ok(()),
                Ok(_) => Err(OutputError::ValidationFailed(
                    "the staged print file changed since it was validated".into(),
                )),
                Err(e) => Err(OutputError::Io(e)),
            },
        };
        if let Err(e) = checked {
            drop_artifact();
            return self.end_error(id, e);
        }
        let path_text = artifact.to_string_lossy().into_owned();
        if matches!(
            self.commit_intent(id, spool, cancel, &path_text),
            Commit::Stop
        ) {
            if !self.closed.load(Ordering::SeqCst) {
                drop_artifact();
            }
            return;
        }
        if self.closed.load(Ordering::SeqCst) {
            return;
        }
        let request = SpoolRequest {
            queue: spool.queue.clone(),
            nonce: spool.nonce.clone(),
            title: spool.title.clone(),
            copies: spool.copies,
            file: artifact.clone(),
        };
        let attempt = self.runner.submit(&request, self.submit_deadline);
        if self.closed.load(Ordering::SeqCst) {
            return;
        }
        match attempt {
            SpoolAttempt::Acknowledged(receipt) => {
                self.record_outcome(
                    id,
                    Resolution::Acknowledged {
                        job_id: receipt.job_id.clone(),
                    },
                );
                drop_artifact();
                self.end(
                    id,
                    OutputOutcome::Spooled {
                        queue: receipt.queue_name,
                        job_id: receipt.job_id,
                        nonce: receipt.nonce,
                    },
                );
            }
            SpoolAttempt::Refused { reason } => {
                self.record_outcome(
                    id,
                    Resolution::Refused {
                        reason: reason.clone(),
                    },
                );
                drop_artifact();
                self.end_error(id, OutputError::SpoolFailed(reason));
            }
            // The runner may still be reading the artifact, and a retry needs
            // it, so it stays.
            SpoolAttempt::Unknown { reason } => {
                self.record_outcome(
                    id,
                    Resolution::Unknown {
                        reason: reason.clone(),
                    },
                );
                self.end(
                    id,
                    OutputOutcome::Unknown {
                        queue: spool.queue.clone(),
                        nonce: spool.nonce.clone(),
                        reason,
                    },
                );
            }
        }
    }

    /// The band route. Admission happens before the intent, so a cancel still
    /// wins there. Bands reach the spooler after the intent, so the hash check
    /// before `EndDoc` refuses with a journalled `source_changed` outcome.
    fn run_raster_spool(
        &self,
        id: u64,
        work: &Arc<Work>,
        spool: &SpoolInfo,
        raster: &Arc<dyn RasterSubmit>,
        cancel: &CancelToken,
    ) {
        let watch = self.watch(id, false, false);
        watch.stage(OutputStage::Reserving);
        let failure: Arc<Mutex<Option<OutputError>>> = Arc::new(Mutex::new(None));
        let feeder = match BandFeeder::start(
            work.clone(),
            self.governor.clone(),
            cancel.clone(),
            failure.clone(),
        ) {
            Ok(feeder) => feeder,
            Err(e) => return self.end_error(id, e),
        };
        self.set_state(id, T::Submitting.token());
        if let Some(hook) = &self.hook {
            hook.before_intent(OutputJobId(id));
        }
        if let Err(e) = self.sources_unchanged(&work.sources) {
            return self.end_error(id, e);
        }
        if matches!(self.commit_intent(id, spool, cancel, ""), Commit::Stop) {
            return;
        }
        if self.closed.load(Ordering::SeqCst) {
            return;
        }
        let attempt = raster.submit_raster(
            RasterJob {
                queue: spool.queue.clone(),
                nonce: spool.nonce.clone(),
                output: self.raster_output.clone(),
                band_rows: BAND_ROWS,
                source: Box::new(feeder),
            },
            RASTER_SUBMIT_DEADLINE.max(self.submit_deadline),
        );
        if self.closed.load(Ordering::SeqCst) {
            return;
        }
        match attempt {
            SpoolAttempt::Acknowledged(receipt) => {
                self.record_outcome(
                    id,
                    Resolution::Acknowledged {
                        job_id: receipt.job_id.clone(),
                    },
                );
                self.end(
                    id,
                    OutputOutcome::Spooled {
                        queue: receipt.queue_name,
                        job_id: receipt.job_id,
                        nonce: receipt.nonce,
                    },
                );
            }
            SpoolAttempt::Refused { reason } => match lock(&failure).take() {
                Some(OutputError::SourceChanged { path }) => {
                    self.record_outcome(
                        id,
                        Resolution::SourceChanged {
                            path: path.display().to_string(),
                        },
                    );
                    self.end_error(id, OutputError::SourceChanged { path });
                }
                other => {
                    let reason = other.map_or(reason, |e| e.to_string());
                    self.record_outcome(
                        id,
                        Resolution::Refused {
                            reason: reason.clone(),
                        },
                    );
                    self.end_error(id, OutputError::SpoolFailed(reason));
                }
            },
            SpoolAttempt::Unknown { reason } => {
                self.record_outcome(
                    id,
                    Resolution::Unknown {
                        reason: reason.clone(),
                    },
                );
                self.end(
                    id,
                    OutputOutcome::Unknown {
                        queue: spool.queue.clone(),
                        nonce: spool.nonce.clone(),
                        reason,
                    },
                );
            }
        }
    }
}

// ------------------------------------------------------------------ band route

enum FeedAsk {
    Band,
    Finish,
}

enum FeedReply {
    Band(Vec<u8>),
    Finished,
    Failed(String),
}

/// A [`BandSource`] that must be `'static` over a composer that borrows its
/// permit, so a thread owns the permit and the composer and answers requests.
/// That thread lives as long as the spool worker holds this source, whatever
/// the caller's deadline did.
struct BandFeeder {
    work: Arc<Work>,
    page: usize,
    ask: mpsc::Sender<FeedAsk>,
    reply: mpsc::Receiver<FeedReply>,
}

impl BandFeeder {
    /// Returns once the job is admitted. A cancel or the 5 s admission timeout
    /// ends the wait.
    fn start(
        work: Arc<Work>,
        governor: MemoryGovernor,
        cancel: CancelToken,
        failure: Arc<Mutex<Option<OutputError>>>,
    ) -> Result<BandFeeder, OutputError> {
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), OutputError>>();
        let (ask_tx, ask_rx) = mpsc::channel::<FeedAsk>();
        let (reply_tx, reply_rx) = mpsc::channel::<FeedReply>();
        let owned = work.clone();
        std::thread::Builder::new()
            .name("fotella-output-bands".into())
            .spawn(move || {
                feed_bands(
                    &owned, &governor, &cancel, &ready_tx, &ask_rx, &reply_tx, &failure,
                );
            })
            .map_err(|e| OutputError::Io(format!("band thread: {e}")))?;
        ready_rx
            .recv()
            .map_err(|_| OutputError::Io("the band thread stopped".into()))??;
        Ok(BandFeeder {
            work,
            page: 0,
            ask: ask_tx,
            reply: reply_rx,
        })
    }

    fn call(&self, ask: FeedAsk) -> Result<FeedReply, String> {
        self.ask
            .send(ask)
            .map_err(|_| "the band thread stopped".to_owned())?;
        self.reply
            .recv()
            .map_err(|_| "the band thread stopped".to_owned())
    }
}

fn feed_bands(
    work: &Work,
    governor: &MemoryGovernor,
    cancel: &CancelToken,
    ready: &mpsc::Sender<Result<(), OutputError>>,
    asks: &mpsc::Receiver<FeedAsk>,
    replies: &mpsc::Sender<FeedReply>,
    failure: &Mutex<Option<OutputError>>,
) {
    // The copy handed to the spool thread and its DIB are band sized, so the
    // plan is made under a budget that leaves room for both, and both lie
    // inside this permit.
    let admitted = (|| {
        let first = plan_document(&work.doc, &work.sources, governor.budget_bytes())?;
        let extra = first.band_bytes.saturating_mul(2);
        let plan = plan_document(
            &work.doc,
            &work.sources,
            governor.budget_bytes().saturating_sub(extra),
        )?;
        let mut request = plan.request();
        request.peak_bytes = request.peak_bytes.saturating_add(extra);
        let permit = governor.admit(request, cancel)?;
        Ok::<_, OutputError>((plan, permit, extra))
    })();
    let (plan, permit, extra) = match admitted {
        Ok(v) => v,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    let composer = BandComposer::with_plan(&work.doc, &work.sources, &permit, &plan);
    let mut composer = match composer {
        Ok(c) => c,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    let _extra = match permit.lease(MemoryKind::CpuScratch, extra) {
        Ok(lease) => lease,
        Err(e) => {
            let _ = ready.send(Err(e.into()));
            return;
        }
    };
    if ready.send(Ok(())).is_err() {
        return;
    }
    // Past the intent a cancel promises nothing, so the bands ignore the
    // user's token. Dropping the composer aborts through the guard.
    let never = CancelToken::new();
    while let Ok(ask) = asks.recv() {
        match ask {
            FeedAsk::Band => match composer.next_band(&never) {
                Ok(Some(band)) => {
                    if replies.send(FeedReply::Band(band.rgb().to_vec())).is_err() {
                        return;
                    }
                }
                Ok(None) => {
                    let _ = replies.send(FeedReply::Failed("the composer ended early".into()));
                    return;
                }
                Err(e) => {
                    let text = e.to_string();
                    *lock(failure) = Some(e);
                    let _ = replies.send(FeedReply::Failed(text));
                    return;
                }
            },
            FeedAsk::Finish => {
                let reply = match composer.finish(&never) {
                    Ok(_) => FeedReply::Finished,
                    Err(e) => {
                        let text = e.to_string();
                        *lock(failure) = Some(e);
                        FeedReply::Failed(text)
                    }
                };
                let _ = replies.send(reply);
                return;
            }
        }
    }
}

impl BandSource for BandFeeder {
    fn next_page(&mut self) -> Result<Option<RasterPage>, String> {
        let Some(page) = self.work.doc.pages.get(self.page) else {
            return Ok(None);
        };
        self.page += 1;
        let (width, height) = page_px(page.width_pt, page.height_pt, self.work.doc.dpi);
        Ok(Some(RasterPage { width, height }))
    }

    fn next_band(&mut self, _rows: u32) -> Result<Vec<u8>, String> {
        match self.call(FeedAsk::Band)? {
            FeedReply::Band(rgb) => Ok(rgb),
            FeedReply::Failed(why) => Err(why),
            FeedReply::Finished => Err("the composer already finished".into()),
        }
    }

    fn finish(&mut self) -> Result<(), String> {
        match self.call(FeedAsk::Finish)? {
            FeedReply::Finished => Ok(()),
            FeedReply::Failed(why) => Err(why),
            FeedReply::Band(_) => Err("the composer sent a band at finish".into()),
        }
    }
}

// ------------------------------------------------------------------ the seam

impl OutputSurface for OutputWorker {
    fn discover(&self) -> SpoolAvailability {
        (self.inner.discovery)()
    }

    fn enqueue(&self, request: OutputRequest) -> Result<OutputJobId, String> {
        let inner = &self.inner;
        if request.sources.is_empty() || request.sources.len() > MAX_COLLAGE_INPUTS {
            return Err(format!(
                "{} photos is outside 1..={MAX_COLLAGE_INPUTS}",
                request.sources.len()
            ));
        }
        let (doc, count) = match &request.content {
            OutputContent::Print(spec) => (layout_template(spec), spec.input_count),
            OutputContent::Collage(spec) => (layout_collage(spec), spec.input_count),
        };
        if count != request.sources.len() {
            return Err(format!(
                "the layout has {count} inputs and the job has {} photos",
                request.sources.len()
            ));
        }
        let doc = doc.map_err(|e| e.to_string())?;
        check_document(&doc, MAX_COLLAGE_INPUTS).map_err(|e| e.to_string())?;
        let spool = match &request.target {
            OutputTarget::PrintSpool {
                queue,
                title,
                copies,
            } => {
                if queue.is_empty() {
                    return Err("no printer is chosen".into());
                }
                if let Some(e) = self.journal_error() {
                    return Err(format!("printing needs the print journal: {e}"));
                }
                // `RasterJob` carries no copy count.
                if inner.raster.is_some() && copies.get() != 1 {
                    return Err("this print route sends one copy at a time".into());
                }
                Some(SpoolInfo {
                    queue: queue.clone(),
                    title: title.clone(),
                    copies: *copies,
                    nonce: String::new(),
                    artifact: None,
                    artifact_hash: [0; 32],
                })
            }
            _ => None,
        };
        let sources = request
            .sources
            .iter()
            .map(|p| capture_source(p, &inner.governor))
            .collect::<Result<Vec<_>, _>>()?;
        let label = label_of(&request);
        let work = Arc::new(Work {
            doc,
            sources: OutputSources(sources),
            target: request.target,
        });
        let mut table = lock(&inner.table);
        let id = table.next_id;
        table.next_id += 1;
        table.jobs.push(Job {
            id,
            label,
            state: T::Queued.token(),
            progress: None,
            outcome: None,
            cancellable: true,
            cancel: CancelToken::new(),
            work: Some(work),
            spool: spool.map(|mut s| {
                s.nonce = new_nonce(id);
                s
            }),
            retry_of: None,
            retried: false,
            intent_recorded: false,
        });
        table.queue.push_back(id);
        drop(table);
        inner.wake.notify_all();
        Ok(OutputJobId(id))
    }

    fn cancel(&self, id: OutputJobId) {
        let mut table = lock(&self.inner.table);
        let queued = table.queue.iter().position(|q| *q == id.0);
        if let Some(at) = queued {
            table.queue.remove(at);
        }
        if let Some(job) = table.job(id.0) {
            if queued.is_some() {
                Inner::finish(job, OutputOutcome::Cancelled);
            } else if job.outcome.is_none() {
                job.cancel.cancel();
            }
        }
        table.settle(id.0);
    }

    fn jobs(&self) -> Vec<OutputJobView> {
        lock(&self.inner.table)
            .jobs
            .iter()
            .map(|j| OutputJobView {
                id: OutputJobId(j.id),
                label: j.label.clone(),
                state: j.state,
                progress: j.progress,
                outcome: j.outcome.clone(),
                cancellable: j.cancellable,
            })
            .collect()
    }

    fn check_unknown(&self, id: OutputJobId) -> Result<(), String> {
        let inner = &self.inner;
        let (queue, nonce) = {
            let mut table = lock(&inner.table);
            let job = table.job(id.0).ok_or("no such job")?;
            match &job.outcome {
                Some(OutputOutcome::Unknown { queue, nonce, .. }) => (queue.clone(), nonce.clone()),
                _ => return Err("this job's outcome is already known".into()),
            }
        };
        match inner.runner.lookup(&queue, &nonce, inner.lookup_deadline) {
            SpoolLookup::Found { job_id, state } => {
                // IPP job-state 7 is canceled and 8 is aborted: the spooler had
                // the job and says it will not print.
                let ended = matches!(state.as_str(), "ipp-state:7" | "ipp-state:8");
                let (resolution, outcome) = if ended {
                    let message =
                        format!("the spooler reports job {job_id} cancelled or aborted ({state})");
                    (
                        Resolution::SpoolerEnded {
                            reason: message.clone(),
                        },
                        OutputOutcome::Failed {
                            token: SPOOL_FAILED.to_owned(),
                            message,
                        },
                    )
                } else {
                    (
                        Resolution::Acknowledged {
                            job_id: job_id.clone(),
                        },
                        OutputOutcome::Spooled {
                            queue,
                            job_id,
                            nonce,
                        },
                    )
                };
                // The file record comes first: a job shown as resolved must
                // stay resolved after a restart.
                inner.append(&Record::Outcome {
                    id: id.0,
                    utc_secs: now_secs(),
                    resolution,
                })?;
                let mut table = lock(&inner.table);
                if let Some(job) = table.job(id.0) {
                    Inner::finish(job, outcome);
                }
                table.settle(id.0);
                Ok(())
            }
            // An absent job is not evidence of anything.
            SpoolLookup::NotFound => Ok(()),
            SpoolLookup::LookupFailed(why) => Err(why),
        }
    }

    fn retry_unknown(
        &self,
        id: OutputJobId,
        _accepted: DuplicateRiskAccepted,
    ) -> Result<OutputJobId, String> {
        let inner = &self.inner;
        if let Some(e) = self.journal_error() {
            return Err(format!("printing needs the print journal: {e}"));
        }
        // WI-07: a deadline outcome may still have reached the queue, so the
        // job is looked up by its nonce before it is sent again. A job found
        // there is resolved and not sent. A failed lookup does not block the
        // retry: the dialog's proof already accepts the duplicate risk.
        if self.check_unknown(id).is_ok() {
            let table = lock(&inner.table);
            let resolved = table.jobs.iter().any(|j| {
                j.id == id.0 && !matches!(j.outcome, Some(OutputOutcome::Unknown { .. }))
            });
            if resolved {
                return Err(
                    "the print queue already has this job, so it was not sent again".into(),
                );
            }
        }
        let mut table = lock(&inner.table);
        let new_id = table.next_id;
        let job = table.job(id.0).ok_or("no such job")?;
        if !matches!(job.outcome, Some(OutputOutcome::Unknown { .. })) {
            return Err("only a job whose result is unknown can be sent again".into());
        }
        if job.retried {
            return Err("this job was already sent again".into());
        }
        let mut spool = job.spool.clone().ok_or("this job has no print details")?;
        if job.work.is_none() && spool.artifact.as_ref().is_none_or(|a| !a.is_file()) {
            return Err(
                "the print file is gone and the photos were not kept; print them again".into(),
            );
        }
        if spool.artifact.as_ref().is_some_and(|a| !a.is_file()) {
            return Err("the print file is gone; print the photos again".into());
        }
        spool.nonce = new_nonce(new_id);
        let (label, work) = (job.label.clone(), job.work.clone());
        job.retried = true;
        table.next_id += 1;
        table.jobs.push(Job {
            id: new_id,
            label,
            state: T::Queued.token(),
            progress: None,
            outcome: None,
            cancellable: true,
            cancel: CancelToken::new(),
            work,
            spool: Some(spool),
            retry_of: Some(id.0),
            retried: false,
            intent_recorded: false,
        });
        table.queue.push_back(new_id);
        drop(table);
        inner.wake.notify_all();
        Ok(OutputJobId(new_id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    /// A runner that counts submits and lookups. Lookup finds the job only
    /// when `found` is set.
    #[derive(Default)]
    struct CountingRunner {
        submits: AtomicUsize,
        lookups: AtomicUsize,
        found: AtomicBool,
    }

    impl SpoolRunner for CountingRunner {
        fn submit(&self, _job: &SpoolRequest, _deadline: Duration) -> SpoolAttempt {
            self.submits.fetch_add(1, Ordering::SeqCst);
            SpoolAttempt::Refused {
                reason: "test runner".into(),
            }
        }
        fn lookup(&self, queue: &str, _nonce: &str, _deadline: Duration) -> SpoolLookup {
            self.lookups.fetch_add(1, Ordering::SeqCst);
            if self.found.load(Ordering::SeqCst) {
                SpoolLookup::Found {
                    job_id: format!("{queue}-7"),
                    state: "ipp-state:5".into(),
                }
            } else {
                SpoolLookup::NotFound
            }
        }
    }

    fn tempdir(name: &str) -> PathBuf {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "fotella-output-journal-{name}-{n}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn intent(id: u64) -> Record {
        Record::Intent(Intent {
            id,
            retry_of: None,
            copies: 1,
            utc_secs: 1_700_000_000,
            queue: "office".into(),
            nonce: format!("nonce-{id}"),
            title: "photo".into(),
            label: format!("job {id}"),
            artifact: String::new(),
            artifact_hash: [7; 32],
        })
    }

    fn acknowledged(id: u64) -> Record {
        Record::Outcome {
            id,
            utc_secs: 1_700_000_001,
            resolution: Resolution::Acknowledged {
                job_id: format!("office-{id}"),
            },
        }
    }

    fn header() -> Vec<u8> {
        let mut bytes = JOURNAL_MAGIC.to_vec();
        bytes.push(JOURNAL_VERSION);
        bytes
    }

    /// The journal bytes of `records`, and the offset each frame starts at.
    fn journal_of(records: &[Record]) -> (Vec<u8>, Vec<usize>) {
        let mut bytes = header();
        let mut starts = Vec::new();
        for record in records {
            starts.push(bytes.len());
            bytes.extend_from_slice(&frame_payload(&encode(record)));
        }
        (bytes, starts)
    }

    fn worker(dir: &Path, runner: Arc<CountingRunner>) -> OutputWorker {
        OutputWorker::new(
            runner,
            Arc::new(|| SpoolAvailability::NotReachable {
                state: "test".into(),
                reason: "test".into(),
            }),
            dir,
            MemoryGovernor::new(512 << 20).unwrap(),
            None,
        )
    }

    fn kept(dir: &Path, tag: &str) -> Vec<PathBuf> {
        let prefix = format!("{JOURNAL_FILE}.{tag}-");
        let mut found: Vec<PathBuf> = fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with(&prefix))
            })
            .collect();
        found.sort();
        found
    }

    #[test]
    fn final_frame_bitflip_is_corrupt_not_torn() {
        let (mut bytes, starts) = journal_of(&[intent(1), acknowledged(1)]);
        // A byte inside the final record's payload: the frame is whole.
        bytes[starts[1] + 6] ^= 0x01;
        match parse_journal(&bytes).unwrap() {
            Parsed::Corrupt { records, corrupt } => {
                assert_eq!(
                    corrupt,
                    JournalCorrupt {
                        at: starts[1] as u64,
                        kind: CorruptKind::ChecksumMismatch,
                    }
                );
                assert_eq!(records, vec![intent(1)]);
            }
            other => panic!("a whole frame that fails its check is not torn: {other:?}"),
        }

        // Through the worker: the outcome is lost, so the job is unknown and
        // says the journal was preserved, rather than vanishing as torn.
        let dir = tempdir("bitflip");
        fs::write(dir.join(JOURNAL_FILE), &bytes).unwrap();
        let w = worker(&dir, Arc::default());
        assert!(w.journal_error().is_none(), "{:?}", w.journal_error());
        let jobs = w.jobs();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].state, "unknown");
        match &jobs[0].outcome {
            Some(OutputOutcome::Unknown { reason, .. }) => {
                assert!(reason.starts_with("outcome unknown, journal preserved"), "{reason}");
            }
            other => panic!("{other:?}"),
        }
        let notice = w.journal_notice().expect("one notice");
        assert_eq!(notice.corrupt.kind, CorruptKind::ChecksumMismatch);
        drop(w);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn torn_tail_still_truncated() {
        let (good, _) = journal_of(&[intent(1)]);
        let mut bytes = good.clone();
        // A length that promises more than the file holds.
        bytes.extend_from_slice(&[200, 0, 0, 0, 1, 2, 3]);
        assert_eq!(
            parse_journal(&bytes).unwrap(),
            Parsed::Clean {
                records: vec![intent(1)],
                valid_len: good.len() as u64,
            }
        );

        let dir = tempdir("torn");
        let path = dir.join(JOURNAL_FILE);
        fs::write(&path, &bytes).unwrap();
        let (mut journal, records, notice) = Journal::open(&dir).unwrap();
        assert_eq!(records, vec![intent(1)]);
        assert!(notice.is_none());
        journal.append(&acknowledged(1), None).ok().unwrap();
        let after = fs::read(&path).unwrap();
        assert_eq!(&after[..good.len()], &good[..]);
        let (expect, _) = journal_of(&[intent(1), acknowledged(1)]);
        assert_eq!(after, expect, "the torn tail is gone and the new record follows");
        assert!(kept(&dir, "corrupt").is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn torn_tail_bytes_are_preserved_before_truncate() {
        let (good, _) = journal_of(&[intent(1)]);
        let tail = [200u8, 0, 0, 0, 9, 8, 7, 6];
        let mut bytes = good.clone();
        bytes.extend_from_slice(&tail);
        let dir = tempdir("torn-kept");
        let path = dir.join(JOURNAL_FILE);
        fs::write(&path, &bytes).unwrap();
        let (mut journal, _, _) = Journal::open(&dir).unwrap();
        journal.handle().unwrap();
        assert_eq!(fs::read(&path).unwrap(), good, "truncated to the valid prefix");
        let torn = kept(&dir, "torn");
        assert_eq!(torn.len(), 1, "{torn:?}");
        assert_eq!(fs::read(&torn[0]).unwrap(), tail, "the dropped bytes are kept");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn short_header_is_corrupt_not_panic() {
        let (good, _) = journal_of(&[intent(1)]);
        for extra in 1..4usize {
            let mut bytes = good.clone();
            bytes.extend(std::iter::repeat_n(0xAB, extra));
            assert_eq!(
                parse_journal(&bytes).unwrap(),
                Parsed::Corrupt {
                    records: vec![intent(1)],
                    corrupt: JournalCorrupt {
                        at: good.len() as u64,
                        kind: CorruptKind::ShortHeader,
                    },
                },
                "{extra} trailing bytes"
            );
        }
    }

    #[test]
    fn corrupt_journal_is_renamed_never_deleted() {
        let (mut bytes, starts) = journal_of(&[intent(1), intent(2), acknowledged(2)]);
        bytes[starts[1] + 10] ^= 0x80;
        let dir = tempdir("renamed");
        let path = dir.join(JOURNAL_FILE);
        fs::write(&path, &bytes).unwrap();

        let runner = Arc::new(CountingRunner::default());
        let w = worker(&dir, runner.clone());
        assert!(w.journal_error().is_none(), "{:?}", w.journal_error());
        let corrupt = kept(&dir, "corrupt");
        assert_eq!(corrupt.len(), 1, "{corrupt:?}");
        assert_eq!(fs::read(&corrupt[0]).unwrap(), bytes, "kept byte for byte");
        let notice = w.journal_notice().expect("one notice");
        assert_eq!(notice.preserved, corrupt[0]);
        assert_eq!(notice.corrupt.at, starts[1] as u64);
        assert!(notice.message.contains("outcome unknown, journal preserved"));
        // Job 1 is unknown. Job 2's intent was the bad frame, and its outcome
        // after the bad frame still checks, so it is resolved and not shown.
        let ids: Vec<u64> = w.jobs().iter().map(|j| j.id.0).collect();
        assert_eq!(ids, vec![1]);
        drop(w);

        // The fresh journal is in its place and carries the job, so the next
        // open is clean and still lists it as preserved.
        let w = worker(&dir, runner.clone());
        assert!(w.journal_error().is_none());
        assert!(w.journal_notice().is_none());
        assert_eq!(kept(&dir, "corrupt"), corrupt, "the kept file stays");
        let jobs = w.jobs();
        assert_eq!(jobs.iter().map(|j| j.id.0).collect::<Vec<_>>(), vec![1]);
        match &jobs[0].outcome {
            Some(OutputOutcome::Unknown { reason, .. }) => {
                assert!(reason.starts_with("outcome unknown, journal preserved"), "{reason}");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(runner.submits.load(Ordering::SeqCst), 0);
        drop(w);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_job_from_corrupt_journal_is_not_auto_retried() {
        let (mut bytes, starts) = journal_of(&[intent(1), acknowledged(1)]);
        bytes[starts[1] + 6] ^= 0x01;
        let dir = tempdir("no-retry");
        fs::write(dir.join(JOURNAL_FILE), &bytes).unwrap();
        let runner = Arc::new(CountingRunner::default());
        let w = worker(&dir, runner.clone());
        // Give the worker thread time to act if it were going to.
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(runner.submits.load(Ordering::SeqCst), 0);
        assert_eq!(w.jobs().len(), 1);
        assert_eq!(w.jobs()[0].state, "unknown");
        assert!(w.jobs()[0].outcome.is_some());
        drop(w);
        let _ = fs::remove_dir_all(&dir);
    }

    /// An unknown job, from a journal holding only its intent.
    fn unknown_from_journal(name: &str, runner: Arc<CountingRunner>) -> (PathBuf, OutputWorker) {
        let (bytes, _) = journal_of(&[intent(1)]);
        let dir = tempdir(name);
        fs::write(dir.join(JOURNAL_FILE), &bytes).unwrap();
        let w = worker(&dir, runner);
        assert_eq!(w.jobs()[0].state, "unknown");
        (dir, w)
    }

    #[test]
    fn retry_looks_the_job_up_first_and_refuses_when_found() {
        let runner = Arc::new(CountingRunner::default());
        runner.found.store(true, Ordering::SeqCst);
        let (dir, w) = unknown_from_journal("retry-found", runner.clone());
        let err = w
            .retry_unknown(OutputJobId(1), DuplicateRiskAccepted)
            .unwrap_err();
        assert!(err.contains("already has this job"), "{err}");
        assert_eq!(runner.lookups.load(Ordering::SeqCst), 1);
        assert_eq!(runner.submits.load(Ordering::SeqCst), 0);
        assert!(matches!(
            w.jobs()[0].outcome,
            Some(OutputOutcome::Spooled { .. })
        ));
        drop(w);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn retry_looks_the_job_up_first_and_goes_on_when_absent() {
        let runner = Arc::new(CountingRunner::default());
        let (dir, w) = unknown_from_journal("retry-absent", runner.clone());
        // The intent names no artifact, so the retry stops at the file check,
        // after the lookup.
        let err = w
            .retry_unknown(OutputJobId(1), DuplicateRiskAccepted)
            .unwrap_err();
        assert!(err.contains("print file is gone"), "{err}");
        assert_eq!(runner.lookups.load(Ordering::SeqCst), 1);
        assert_eq!(w.jobs()[0].state, "unknown");
        drop(w);
        let _ = fs::remove_dir_all(&dir);
    }
}
