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
//! then frames (u32 LE length, payload, 16 byte BLAKE3 check). The framing,
//! the check and the rules below live in `fotella_core::journal::Journal`,
//! which this module uses over its own [`Record`] payload. One writer holds
//! `output-journal.fojl.lock` for the life of the worker: a second worker over
//! the same directory is refused and changes nothing. A frame is torn only when the file ends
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
use std::fs;
use std::io;
use std::num::NonZeroU32;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use fotella_core::durable::{
    file_key, stat_source, sweep_output_stages, Durability, PublishCheckpoint, PublishFault,
    SourceStat, UncachedReader, PUBLISH_SCRATCH_BYTES,
};
use fotella_core::journal::{CorruptKind, JournalCorrupt, JournalRecord};
use fotella_core::output::{OutputJobId, OutputJobState, OutputProgress};
use fotella_core::platform_capability::{
    CapabilityReport, CapabilityStatus, PrintOutcome, PrintSpool,
};
use fotella_core::{CancelToken, MemoryGovernor, MemoryKind};
use fotella_image::{DeclaredColour, RawTileSource, SourceColour, TileSource};
use fotella_print::collage::layout_collage;
use fotella_print::contact::layout_contact_sheet;
use fotella_print::layout::{
    check_document, layout_template, page_px, LayoutDocument, BAND_ROWS, MAX_COLLAGE_INPUTS,
};
use fotella_print::spool::windows::{BandSource, Gdi, RasterJob, RasterPage};
use fotella_print::spool::{SpoolAttempt, SpoolLookup, SpoolRequest, SpoolRunner};
use fotella_print::{
    output_record, plan_document_with_loader, write_pdf_observed_with_loader,
    write_raster_observed_with_loader, BandComposer, LinearOutput, LoadedLinear, LoaderProbe,
    OutputError, OutputObserver, OutputSource, OutputSources, OutputStage, OutputTarget,
    RasterSourceLoader, SourceLoader,
};
use fotella_ui::print_view::{
    DuplicateRiskAccepted, OutputContent, OutputJobView, OutputOutcome, OutputRequest,
    OutputSurface, SpoolAvailability,
};

use crate::sidecar::FOTELLA_SIDECAR;

/// The output job's path loader: encoded rasters through the print crate's
/// own loader, RAW photos through the isolated worker.
///
/// Ruling 2026-11-10 (double count): the permit's governor is the one that
/// counts. A RAW develop inside a job leases from `AdmissionPermit::governor`
/// through `RawSources::output` and opens no second governor. A RAW probe
/// runs once per photo before the job asks for its permit, on the
/// application governor, and its frame drops at once. After `seal` the
/// loader answers probes from those facts only, and a photo it has not
/// probed is a per-photo error, never a worker run on the parent governor.
struct OutputSourceLoader {
    raw: crate::raw::RawSources,
    probes: Mutex<std::collections::HashMap<PathBuf, (SourceStat, crate::raw::RawOutputProbe)>>,
    sealed: std::sync::atomic::AtomicBool,
    /// The job's token. A cancel stops the pre-admission probes between
    /// photos, so a cancel does not wait for every worker probe to end.
    cancel: CancelToken,
}

impl OutputSourceLoader {
    fn new(governor: &MemoryGovernor, cancel: &CancelToken) -> OutputSourceLoader {
        OutputSourceLoader::with_worker(crate::raw::worker_path(), governor, cancel)
    }

    fn with_worker(
        worker: PathBuf,
        governor: &MemoryGovernor,
        cancel: &CancelToken,
    ) -> OutputSourceLoader {
        OutputSourceLoader {
            raw: crate::raw::RawSources::new(worker, governor.clone()),
            probes: Mutex::default(),
            sealed: std::sync::atomic::AtomicBool::new(false),
            cancel: cancel.clone(),
        }
    }

    /// Stop probing through the worker. The job calls this once its permit
    /// is admitted.
    fn seal(&self) {
        self.sealed
            .store(true, std::sync::atomic::Ordering::Release);
    }
}

/// The reason a RAW photo did not develop, as the print dialog names it.
fn raw_reason(e: &fotella_image::RawDecodeError) -> String {
    use fotella_image::RawDecodeError as E;
    match e {
        E::Spawn { .. } => format!("the RAW worker is missing or did not start: {e}"),
        E::Timeout { .. } => format!("the RAW worker timed out: {e}"),
        E::Admission { .. } | E::MemoryCeiling { .. } => {
            format!("the RAW develop was refused memory: {e}")
        }
        _ => e.to_string(),
    }
}

/// A job's loader with every RAW the document uses probed, then sealed, all
/// before the PDF route asks for its permit.
fn prepared_loader(
    work: &Work,
    governor: &MemoryGovernor,
    cancel: &CancelToken,
) -> Result<OutputSourceLoader, OutputError> {
    let loader = OutputSourceLoader::new(governor, cancel);
    plan_document_with_loader(&work.doc, &work.sources, governor.budget_bytes(), &loader)?;
    loader.seal();
    Ok(loader)
}

/// The RAW develop recipe stored in an edit record, if any.
fn stored_recipe(record: &fotella_edit::StackRecord) -> Option<&fotella_image::RawDevelopRecipe> {
    match record {
        fotella_edit::StackRecord::V2(stack) => stack.raw_develop(),
        fotella_edit::StackRecord::V3(stack) => stack.raw_develop(),
        fotella_edit::StackRecord::V1(_) => None,
    }
}

struct RawLoaded {
    path: PathBuf,
    shared: Arc<crate::raw::RawShared>,
    recipe: fotella_image::RawDevelopRecipe,
}

impl LoadedLinear for RawLoaded {
    fn retained_bytes(&self) -> u64 {
        self.shared.source.leased_bytes()
    }

    fn with_tile_source(
        &mut self,
        render: &mut dyn FnMut(&mut dyn TileSource, u64) -> Result<LinearOutput, OutputError>,
    ) -> Result<LinearOutput, OutputError> {
        let frame = self
            .shared
            .source
            .raw_frame()
            .ok_or_else(|| OutputError::SourceDecode {
                path: self.path.clone(),
                reason: "the worker returned no RAW frame".into(),
            })?;
        let mut source =
            RawTileSource::new(frame, &self.recipe).map_err(|e| OutputError::SourceDecode {
                path: self.path.clone(),
                reason: e.to_string(),
            })?;
        render(&mut source, self.shared.source.leased_bytes())
    }
}

impl SourceLoader for OutputSourceLoader {
    fn probe(&self, source: &OutputSource) -> Result<LoaderProbe, OutputError> {
        let path = source.path.as_path();
        if !crate::raw::is_raw(path) {
            return RasterSourceLoader.probe(source);
        }
        let decode_error = |reason: String| OutputError::SourceDecode {
            path: path.to_path_buf(),
            reason,
        };
        let stat = stat_source(path).map_err(|e| decode_error(e.to_string()))?;
        let kept = lock(&self.probes)
            .get(path)
            .filter(|(kept, _)| *kept == stat)
            .map(|(_, probe)| *probe);
        let probe = match kept {
            Some(probe) => probe,
            None if self.sealed.load(std::sync::atomic::Ordering::Acquire) => {
                return Err(decode_error(
                    "the RAW photo changed after the job was planned".into(),
                ));
            }
            None => {
                if self.cancel.is_cancelled() {
                    return Err(OutputError::Cancelled);
                }
                let probe = self
                    .raw
                    .output_probe(path)
                    .map_err(|e| decode_error(raw_reason(&e)))?;
                lock(&self.probes).insert(path.to_path_buf(), (stat, probe));
                probe
            }
        };
        // Ruling 3 (2026-11-10), closed 2026-11-11: the planned size follows
        // the recipe the render uses. A stored recipe wins over the as-shot
        // one, as in `load_linear`, so a stored quarter turn swaps the sides.
        let (width, height) = match stored_recipe(&output_record(source)?) {
            Some(recipe) => probe.size_for(recipe.orientation),
            None => (probe.width, probe.height),
        };
        Ok(LoaderProbe {
            width,
            height,
            retained_bytes: probe.retained_bytes,
            decode_bytes: probe.decode_bytes,
            // The export refuses this record too (`raw_record` in edits.rs).
            v1_decode_bytes: None,
        })
    }

    fn load_linear(
        &self,
        source: &OutputSource,
        governor: &MemoryGovernor,
        cancel: &CancelToken,
    ) -> Result<Box<dyn LoadedLinear>, OutputError> {
        if !crate::raw::is_raw(&source.path) {
            return RasterSourceLoader.load_linear(source, governor, cancel);
        }
        if cancel.is_cancelled() {
            return Err(OutputError::Cancelled);
        }
        let decode_error = |reason: String| OutputError::SourceDecode {
            path: source.path.clone(),
            reason,
        };
        let record = output_record(source)?;
        let shared = self
            .raw
            .output(&source.path, governor)
            .map_err(|e| decode_error(raw_reason(&e)))?;
        // The stored recipe wins, else the as-shot one, as the export does.
        let recipe = match stored_recipe(&record) {
            Some(r) => r.clone(),
            None => shared.recipe.clone().map_err(decode_error)?,
        };
        Ok(Box::new(RawLoaded {
            path: source.path.clone(),
            shared,
            recipe,
        }))
    }
}

/// `OutputError::SpoolFailed`'s token, for an outcome the journal restores.
const SPOOL_FAILED: &str = "spool_failed";

/// The journal's file name, in the directory that holds `library.sqlite`.
pub const JOURNAL_FILE: &str = "output-journal.fojl";
/// Where spool artifacts live, under the journal directory.
pub const ARTIFACT_DIR: &str = "output-artifacts";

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
pub use fotella_core::journal::AppendFault as JournalFault;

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

impl JournalRecord for Record {
    const LABEL: &'static str = "output journal";

    fn encode(&self) -> Vec<u8> {
        encode(self)
    }

    fn decode(payload: &[u8]) -> Option<Self> {
        decode(payload)
    }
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

/// The output journal: the shared [`fotella_core::journal::Journal`] over
/// [`Record`].
type Journal = fotella_core::journal::Journal<Record>;

/// The journal under `dir` and its records. Takes the journal's lock first (a
/// second opener is refused with the `JournalBusy` text and changes nothing).
/// A corrupt journal is set aside by the shared type, never deleted or
/// truncated, and the jobs it leaves unresolved are written into the fresh
/// journal as outcome unknown, journal preserved.
fn open_journal(dir: &Path) -> Result<(Journal, Vec<Record>, Option<JournalNotice>), String> {
    let path = dir.join(JOURNAL_FILE);
    let opened = Journal::open_for_append(&path).map_err(|e| e.to_string())?;
    let Some(salvaged) = opened.corrupt else {
        return Ok((opened.journal, opened.records, None));
    };
    let notice = JournalNotice::new(salvaged.corrupt, salvaged.preserved);
    let mut fresh = opened.journal;
    let records = carry_forward(&mut fresh, opened.records, &notice).map_err(|e| {
        format!(
            "the output journal was corrupt and is kept at {}, but the new journal could not be \
             written: {e}",
            notice.preserved.display()
        )
    })?;
    Ok((fresh, records, Some(notice)))
}

/// Write the records that still check into the fresh journal, and mark every
/// job they leave unresolved as outcome unknown, journal preserved, so the
/// jobs stay listed after a restart. Returns what was written.
fn carry_forward(
    journal: &mut Journal,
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
        .iter()
        .filter(|(_, r)| matches!(r, None | Some(Resolution::Unknown { .. })))
        .map(|(id, _)| Record::Outcome {
            id: *id,
            utc_secs: now_secs(),
            resolution: Resolution::Unknown {
                reason: reason.clone(),
            },
        })
        .collect();
    let intents: Vec<u64> = last.keys().copied().collect();
    drop(last);
    // An outcome whose intent was the bad frame is dropped: a later job
    // can take that id in the fresh journal, and must not inherit it.
    let mut written: Vec<Record> = salvaged
        .into_iter()
        .filter(|r| match r {
            Record::Intent(_) => true,
            Record::Outcome { id, .. } => intents.contains(id),
        })
        .collect();
    written.extend(marks);
    for record in &written {
        journal.append(record, None).map_err(|f| f.error)?;
    }
    Ok(written)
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
    /// Why the worker thread did not start, when it did not. Set once, before
    /// the worker is handed out. Every request is refused with it.
    start_failure: OnceLock<String>,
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

    /// Every seam, including the band route and the deadlines. A worker thread
    /// the system refuses to start does not panic: the worker comes back
    /// closed to work and refuses every request with the reason. Call
    /// [`OutputWorker::open`] to get that failure as an error instead.
    pub fn with_options(options: OutputWorkerOptions) -> OutputWorker {
        let worker = Self::build(options);
        if let Err(error) = Self::spawn_thread(&worker.inner) {
            let reason = format!("the output worker thread did not start: {error}");
            eprintln!("output: {reason}");
            let _ = worker.inner.start_failure.set(reason);
        }
        worker
    }

    /// Open the worker, or say why its thread could not start.
    pub fn open(options: OutputWorkerOptions) -> std::io::Result<OutputWorker> {
        Self::open_with(options, Self::spawn_thread)
    }

    /// [`OutputWorker::open`] with the thread start injected, so a test can
    /// make it fail.
    fn open_with(
        options: OutputWorkerOptions,
        spawn: impl FnOnce(&Arc<Inner>) -> std::io::Result<()>,
    ) -> std::io::Result<OutputWorker> {
        let worker = Self::build(options);
        // On failure the worker drops here and lets go of the journal lock.
        spawn(&worker.inner)?;
        Ok(worker)
    }

    fn spawn_thread(inner: &Arc<Inner>) -> std::io::Result<()> {
        let thread = inner.clone();
        std::thread::Builder::new()
            .name("fotella-output".into())
            .spawn(move || thread.run())
            .map(|_| ())
    }

    fn build(options: OutputWorkerOptions) -> OutputWorker {
        let artifact_dir = options.journal_dir.join(ARTIFACT_DIR);
        let mut table = Table {
            next_id: 1,
            ..Table::default()
        };
        let mut notice = None;
        let journal = fs::create_dir_all(&options.journal_dir)
            .map_err(|e| format!("cannot create {}: {e}", options.journal_dir.display()))
            .and_then(|()| open_journal(&options.journal_dir))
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
            start_failure: OnceLock::new(),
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
        // Let go of the journal's lock now. The worker thread holds `Inner`
        // until it notices `closed`, and a job in flight writes nothing
        // further, so the next opener must not wait for the thread.
        *lock(&self.inner.journal) = Err("the output worker was closed".to_owned());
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
    let colour = if crate::raw::is_raw(path) {
        SourceColour::CameraMatrix
    } else {
        let facts = fotella_image::probe_source_file(path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        match facts.colour {
            DeclaredColour::Refused(reason) => {
                return Err(format!("{}: {reason}", path.display()));
            }
            DeclaredColour::Embedded(info) => SourceColour::Embedded(info),
            DeclaredColour::None => SourceColour::AssumedSrgb,
        }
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
        OutputContent::ContactSheet(_) => "Contact sheet",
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
            OutputTarget::PdfFile { path } => prepared_loader(work, &self.governor, cancel)
                .and_then(|loader| {
                    write_pdf_observed_with_loader(
                        &work.doc,
                        &work.sources,
                        &self.governor,
                        path,
                        OutputJobId(id),
                        cancel,
                        &self.watch(id, true, false),
                        &loader,
                    )
                }),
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
        let loader = OutputSourceLoader::new(&self.governor, cancel);
        let plan = plan_document_with_loader(&work.doc, &work.sources, budget, &loader)?;
        loader.seal();
        let permit = self.governor.admit(plan.raster_request(format), cancel)?;
        write_raster_observed_with_loader(
            &work.doc,
            &work.sources,
            &permit,
            path,
            format,
            OutputJobId(id),
            cancel,
            watch,
            &loader,
        )
    }

    fn run_pdf_spool(&self, id: u64, work: &Work, mut spool: SpoolInfo, cancel: &CancelToken) {
        if let Err(e) = fs::create_dir_all(&self.artifact_dir) {
            return self.end_error(id, OutputError::Io(format!("artifact folder: {e}")));
        }
        let artifact = self
            .artifact_dir
            .join(format!("job-{id}-{}.pdf", spool.nonce));
        let written = prepared_loader(work, &self.governor, cancel).and_then(|loader| {
            write_pdf_observed_with_loader(
                &work.doc,
                &work.sources,
                &self.governor,
                &artifact,
                OutputJobId(id),
                cancel,
                &self.watch(id, false, false),
                &loader,
            )
        });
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
    let loader = OutputSourceLoader::new(governor, cancel);
    let admitted = (|| {
        let first =
            plan_document_with_loader(&work.doc, &work.sources, governor.budget_bytes(), &loader)?;
        let extra = first.band_bytes.saturating_mul(2);
        let plan = plan_document_with_loader(
            &work.doc,
            &work.sources,
            governor.budget_bytes().saturating_sub(extra),
            &loader,
        )?;
        loader.seal();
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
    let composer =
        BandComposer::with_plan_and_loader(&work.doc, &work.sources, &permit, &plan, &loader);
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
        if let Some(reason) = inner.start_failure.get() {
            return Err(reason.clone());
        }
        if request.sources.is_empty() || request.sources.len() > MAX_COLLAGE_INPUTS {
            return Err(format!(
                "{} photos is outside 1..={MAX_COLLAGE_INPUTS}",
                request.sources.len()
            ));
        }
        let (doc, count) = match &request.content {
            OutputContent::Print(spec) => (layout_template(spec), spec.input_count),
            OutputContent::ContactSheet(spec) => {
                let names: Vec<String> = request
                    .sources
                    .iter()
                    .map(|p| {
                        p.file_name().map_or_else(
                            || p.display().to_string(),
                            |n| n.to_string_lossy().into_owned(),
                        )
                    })
                    .collect();
                (layout_contact_sheet(spec, &names), spec.base.input_count)
            }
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
        if let Some(reason) = inner.start_failure.get() {
            return Err(reason.clone());
        }
        if let Some(e) = self.journal_error() {
            return Err(format!("printing needs the print journal: {e}"));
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
    use fotella_core::journal::{parse_journal, Parsed, JOURNAL_MAGIC, JOURNAL_VERSION};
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

    /// WI-13 remainder 4 (part): a cancelled job runs no RAW probe. The
    /// worker path does not exist, so a probe that ran would fail with a
    /// spawn error and not with `Cancelled`.
    #[test]
    fn cancelled_job_runs_no_raw_probe() {
        let dir = tempdir("raw-cancel");
        let photo = dir.join("eos20d-raw.cr2");
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/raw/eos20d-raw.cr2"),
            &photo,
        )
        .unwrap();
        let governor = MemoryGovernor::new(1 << 30).unwrap();
        let source = capture_source(&photo, &governor).unwrap();
        let cancel = CancelToken::new();
        cancel.cancel();
        let loader =
            OutputSourceLoader::with_worker(dir.join("no-such-worker"), &governor, &cancel);
        // No live-token half here: a spawn attempt bumps the process-wide
        // decode counter that the serial RAW tests in `raw.rs` read.
        // `raw_missing_worker_reports_per_photo_error` covers that route.
        assert!(matches!(loader.probe(&source), Err(OutputError::Cancelled)));
        let _ = fs::remove_dir_all(&dir);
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
            bytes.extend_from_slice(&fotella_catalog::import::frame_payload(&encode(record)));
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

    fn options(dir: &Path) -> OutputWorkerOptions {
        OutputWorkerOptions {
            runner: Arc::new(CountingRunner::default()),
            discovery: Arc::new(|| SpoolAvailability::NotReachable {
                state: "test".into(),
                reason: "test".into(),
            }),
            journal_dir: dir.to_path_buf(),
            governor: MemoryGovernor::new(512 << 20).unwrap(),
            hook: None,
            raster: None,
            submit_deadline: SUBMIT_DEADLINE,
            lookup_deadline: LOOKUP_DEADLINE,
            raster_output: None,
        }
    }

    #[test]
    fn output_worker_open_reports_spawn_failure() {
        let dir = std::env::temp_dir().join(format!("fotella-wi37-open-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        // The thread start fails: an error comes back and nothing panics.
        let failed = OutputWorker::open_with(options(&dir), |_| {
            Err(std::io::Error::other("no threads left"))
        });
        let error = match failed {
            Ok(_) => panic!("a refused thread start must be an error"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("no threads left"), "{error}");
        // The failed worker let go of the journal lock: the same directory
        // opens again with a real thread.
        let worker = OutputWorker::open(options(&dir)).expect("the second open starts");
        assert!(worker.journal_error().is_none());
        drop(worker);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn final_frame_bitflip_is_corrupt_not_torn() {
        let (mut bytes, starts) = journal_of(&[intent(1), acknowledged(1)]);
        // A byte inside the final record's payload: the frame is whole.
        bytes[starts[1] + 6] ^= 0x01;
        match parse_journal::<Record>(&bytes).unwrap() {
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
                assert!(
                    reason.starts_with("outcome unknown, journal preserved"),
                    "{reason}"
                );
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
            parse_journal::<Record>(&bytes).unwrap(),
            Parsed::Clean {
                records: vec![intent(1)],
                valid_len: good.len() as u64,
            }
        );

        let dir = tempdir("torn");
        let path = dir.join(JOURNAL_FILE);
        fs::write(&path, &bytes).unwrap();
        let (mut journal, records, notice) = open_journal(&dir).unwrap();
        assert_eq!(records, vec![intent(1)]);
        assert!(notice.is_none());
        journal.append(&acknowledged(1), None).ok().unwrap();
        let after = fs::read(&path).unwrap();
        assert_eq!(&after[..good.len()], &good[..]);
        let (expect, _) = journal_of(&[intent(1), acknowledged(1)]);
        assert_eq!(
            after, expect,
            "the torn tail is gone and the new record follows"
        );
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
        let (mut journal, _, _) = open_journal(&dir).unwrap();
        journal.prepare().unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            good,
            "truncated to the valid prefix"
        );
        let torn = kept(&dir, "torn");
        assert_eq!(torn.len(), 1, "{torn:?}");
        assert_eq!(
            fs::read(&torn[0]).unwrap(),
            tail,
            "the dropped bytes are kept"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn short_header_is_corrupt_not_panic() {
        let (good, _) = journal_of(&[intent(1)]);
        for extra in 1..4usize {
            let mut bytes = good.clone();
            bytes.extend(std::iter::repeat_n(0xAB, extra));
            assert_eq!(
                parse_journal::<Record>(&bytes).unwrap(),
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
        assert!(notice
            .message
            .contains("outcome unknown, journal preserved"));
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
                assert!(
                    reason.starts_with("outcome unknown, journal preserved"),
                    "{reason}"
                );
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

    #[test]
    fn corrupt_intent_leaves_no_orphan_outcome_for_a_reused_id() {
        // Intent 2 is the bad frame; its acknowledged outcome still checks.
        let (mut bytes, starts) = journal_of(&[intent(1), intent(2), acknowledged(2)]);
        bytes[starts[1] + 10] ^= 0x80;
        let dir = tempdir("orphan");
        fs::write(dir.join(JOURNAL_FILE), &bytes).unwrap();
        let (mut journal, records, notice) = open_journal(&dir).unwrap();
        assert!(notice.is_some());
        assert!(
            !records
                .iter()
                .any(|r| matches!(r, Record::Outcome { id: 2, .. })),
            "{records:?}"
        );
        // A later job takes id 2 and its outcome never lands.
        journal.append(&intent(2), None).ok().unwrap();
        drop(journal);
        let w = worker(&dir, Arc::default());
        let mut ids: Vec<(u64, &str)> = w.jobs().iter().map(|j| (j.id.0, j.state)).collect();
        ids.sort();
        assert_eq!(ids, vec![(1, "unknown"), (2, "unknown")]);
        drop(w);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_second_worker_over_one_journal_is_refused_and_truncates_nothing() {
        let (good, _) = journal_of(&[intent(1)]);
        let mut bytes = good.clone();
        bytes.extend_from_slice(&[200, 0, 0, 0, 9]);
        let dir = tempdir("busy");
        let path = dir.join(JOURNAL_FILE);
        fs::write(&path, &bytes).unwrap();
        let first = worker(&dir, Arc::default());
        assert!(first.journal_error().is_none());
        let second = worker(&dir, Arc::default());
        let why = second
            .journal_error()
            .expect("the second worker is refused");
        assert!(why.contains("another writer"), "{why}");
        assert_eq!(
            fs::read(&path).unwrap(),
            bytes,
            "the second open changed nothing"
        );
        assert!(kept(&dir, "torn").is_empty());
        // Closing the first worker frees the journal for the next one.
        drop(first);
        drop(second);
        let third = worker(&dir, Arc::default());
        assert!(
            third.journal_error().is_none(),
            "{:?}",
            third.journal_error()
        );
        drop(third);
        let _ = fs::remove_dir_all(&dir);
    }
}
