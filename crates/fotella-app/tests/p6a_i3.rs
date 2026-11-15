//! The P6A-I3 gate: the real `OutputWorker`, and the gallery driving it.
//!
//! The spooler is a fake, because a green run here must not need a printer.
//! Everything else is real: capture, the PDF and raster writers, the publisher,
//! the governor, the journal file and the gallery's own messages and script
//! steps. Fixtures are written at runtime.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use fotella_app::edits::SidecarEdits;
use fotella_app::output_worker::{
    Discover, GdiLookupRunner, GdiRaster, OutputHook, OutputWorker, OutputWorkerOptions,
    ARTIFACT_DIR, JOURNAL_FILE,
};
use fotella_app::thumbs::ThumbLoader;
use fotella_core::cancel::{AdmissionMode, AdmissionRequest};
use fotella_core::durable::{is_output_staging_name, PublishCheckpoint, PublishFault};
use fotella_core::{CancelToken, MemoryGovernor};
use fotella_edit::{FloatStack, Op, StackRecord};
use fotella_export::ExportFormat;
use fotella_print::layout::{layout_template, PaperSize, PrintTemplate};
use fotella_print::spool::windows::Gdi;
use fotella_print::spool::{SpoolAttempt, SpoolLookup, SpoolRequest, SpoolRunner};
use fotella_print::{validate_pdf_file, OutputObserver, OutputStage, SpoolJobReceipt};
use fotella_ui::edit::{EditStep, EditStore as _};
use fotella_ui::gallery::{self, Entry, Harness};
use fotella_ui::print_view::{
    outcome_text, spool_request, state_text, template_spec, DuplicateRiskAccepted, OutputContent,
    OutputJobId, OutputJobView, OutputOutcome, OutputRequest, OutputSurface, OutputTarget,
    SpoolAvailability,
};

const BUDGET: u64 = 512 << 20;
/// Room for one capture read and nothing a job plan could fit in.
const HEADROOM: u64 = fotella_core::durable::PUBLISH_SCRATCH_BYTES + (64 << 10);
const WAIT: Duration = Duration::from_secs(60);

fn governor() -> MemoryGovernor {
    MemoryGovernor::new(BUDGET).unwrap()
}

fn tempdir(name: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("fotella-p6a-i3-{name}-{n}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

fn photo(dir: &Path, name: &str, seed: u8) -> PathBuf {
    let path = dir.join(name);
    image::RgbImage::from_fn(120, 90, |x, y| {
        image::Rgb([(x as u8).wrapping_mul(2), (y as u8).wrapping_mul(2), seed])
    })
    .save_with_format(&path, image::ImageFormat::Png)
    .unwrap();
    path
}

/// A gate a test opens once. `entered` says a thread reached it.
#[derive(Default)]
struct Gate {
    open: Mutex<bool>,
    changed: Condvar,
    entered: AtomicBool,
}

impl Gate {
    fn pass(&self) {
        self.entered.store(true, Ordering::SeqCst);
        let mut open = self.open.lock().unwrap();
        while !*open {
            open = self.changed.wait(open).unwrap();
        }
    }
    fn release(&self) {
        *self.open.lock().unwrap() = true;
        self.changed.notify_all();
    }
    fn await_entered(&self) {
        wait_until("the gate", || self.entered.load(Ordering::SeqCst));
    }
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + WAIT;
    while !done() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A spooler with a call count, a script and an optional gate.
struct FakeRunner {
    calls: AtomicUsize,
    requests: Mutex<Vec<SpoolRequest>>,
    attempt: Mutex<Option<SpoolAttempt>>,
    lookup: Mutex<SpoolLookup>,
    lookups: AtomicUsize,
}

impl FakeRunner {
    fn new() -> Arc<FakeRunner> {
        Arc::new(FakeRunner {
            calls: AtomicUsize::new(0),
            requests: Mutex::new(Vec::new()),
            attempt: Mutex::new(None),
            lookup: Mutex::new(SpoolLookup::NotFound),
            lookups: AtomicUsize::new(0),
        })
    }
    fn answering(attempt: SpoolAttempt) -> Arc<FakeRunner> {
        let runner = Self::new();
        *runner.attempt.lock().unwrap() = Some(attempt);
        runner
    }
    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl SpoolRunner for FakeRunner {
    fn submit(&self, job: &SpoolRequest, _deadline: Duration) -> SpoolAttempt {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.requests.lock().unwrap().push(job.clone());
        assert!(job.file.is_file(), "the artifact exists during the submit");
        match self.attempt.lock().unwrap().clone() {
            Some(attempt) => attempt,
            None => SpoolAttempt::Acknowledged(SpoolJobReceipt {
                queue_name: job.queue.clone(),
                job_id: format!("{}-7", job.queue),
                nonce: job.nonce.clone(),
            }),
        }
    }
    fn lookup(&self, _queue: &str, _nonce: &str, _deadline: Duration) -> SpoolLookup {
        self.lookups.fetch_add(1, Ordering::SeqCst);
        self.lookup.lock().unwrap().clone()
    }
}

fn unreachable_discovery() -> Discover {
    Arc::new(|| SpoolAvailability::NotReachable {
        state: "failed".into(),
        reason: "no spooler in this test".into(),
    })
}

/// The per-job levers a test pulls.
#[derive(Default)]
struct Levers {
    hold: Mutex<Option<(&'static str, Arc<Gate>)>>,
    before_intent: Mutex<Option<Arc<Gate>>>,
    after_intent: Mutex<Option<Arc<Gate>>>,
    /// Runs before the intent, in `submitting`.
    before_intent_do: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    after_intent_do: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    validation_fault: Mutex<Option<u32>>,
    renamed_fault: AtomicBool,
    seen: Mutex<Vec<&'static str>>,
}

struct Hooked(Arc<Levers>);

fn token(stage: OutputStage) -> &'static str {
    match stage {
        OutputStage::Reserving => "reserving",
        OutputStage::Rendering(_) => "rendering",
        OutputStage::Flushing => "flushing",
        OutputStage::Validating => "validating",
        OutputStage::Publishing => "publishing",
    }
}

impl OutputObserver for Hooked {
    fn stage(&self, stage: OutputStage) {
        let name = token(stage);
        self.0.seen.lock().unwrap().push(name);
        let gate = {
            let hold = self.0.hold.lock().unwrap();
            hold.as_ref()
                .filter(|(at, _)| *at == name)
                .map(|(_, gate)| gate.clone())
        };
        if let Some(gate) = gate {
            gate.pass();
        }
    }
    fn validation_fault_permille(&self) -> Option<u32> {
        *self.0.validation_fault.lock().unwrap()
    }
    fn publish_fault(&self, checkpoint: PublishCheckpoint) -> Option<PublishFault> {
        (checkpoint == PublishCheckpoint::Renamed && self.0.renamed_fault.load(Ordering::SeqCst))
            .then_some(PublishFault::Io(std::io::ErrorKind::Other))
    }
}

impl OutputHook for Levers {
    fn observer(&self, _id: OutputJobId) -> Option<Box<dyn OutputObserver>> {
        None
    }
    fn before_intent(&self, _id: OutputJobId) {
        let gate = self.before_intent.lock().unwrap().clone();
        if let Some(gate) = gate {
            gate.pass();
        }
        let act = self.before_intent_do.lock().unwrap().take();
        if let Some(act) = act {
            act();
        }
    }
    fn after_intent(&self, _id: OutputJobId) {
        let gate = self.after_intent.lock().unwrap().clone();
        if let Some(gate) = gate {
            gate.pass();
        }
        let act = self.after_intent_do.lock().unwrap().take();
        if let Some(act) = act {
            act();
        }
    }
}

/// The hook's `observer` needs the levers' `Arc`, so it wraps them.
struct LeverHook(Arc<Levers>);

impl OutputHook for LeverHook {
    fn observer(&self, _id: OutputJobId) -> Option<Box<dyn OutputObserver>> {
        Some(Box::new(Hooked(self.0.clone())))
    }
    fn before_intent(&self, id: OutputJobId) {
        self.0.before_intent(id);
    }
    fn after_intent(&self, id: OutputJobId) {
        self.0.after_intent(id);
    }
}

struct Rig {
    dir: PathBuf,
    journal: PathBuf,
    photos: Vec<PathBuf>,
    levers: Arc<Levers>,
    gov: MemoryGovernor,
}

impl Rig {
    fn new(name: &str) -> Rig {
        let dir = tempdir(name);
        let journal = dir.join("library");
        std::fs::create_dir_all(&journal).unwrap();
        let photos = vec![photo(&dir, "a.png", 10), photo(&dir, "b.png", 200)];
        Rig {
            dir,
            journal,
            photos,
            levers: Arc::new(Levers::default()),
            gov: governor(),
        }
    }
    fn worker(&self, runner: Arc<dyn SpoolRunner>) -> OutputWorker {
        OutputWorker::new(
            runner,
            unreachable_discovery(),
            &self.journal,
            self.gov.clone(),
            Some(Arc::new(LeverHook(self.levers.clone()))),
        )
    }
    fn pdf_request(&self, out: &Path) -> OutputRequest {
        OutputRequest {
            sources: self.photos.clone(),
            content: OutputContent::Print(template_spec(
                PrintTemplate::MultiUp { rows: 1, cols: 2 },
                PaperSize::Letter,
                72,
                self.photos.len(),
            )),
            target: OutputTarget::PdfFile {
                path: out.to_path_buf(),
            },
        }
    }
    fn spool(&self) -> OutputRequest {
        spool_request(
            template_spec(
                PrintTemplate::MultiUp { rows: 1, cols: 2 },
                PaperSize::Letter,
                72,
                self.photos.len(),
            ),
            &self.photos,
            "office",
        )
    }
    fn artifacts(&self) -> Vec<PathBuf> {
        match std::fs::read_dir(self.journal.join(ARTIFACT_DIR)) {
            Ok(dir) => dir.map(|e| e.unwrap().path()).collect(),
            Err(_) => Vec::new(),
        }
    }
    /// No destination and no stage anywhere the job could have written.
    fn assert_no_output(&self, dest: Option<&Path>) {
        if let Some(dest) = dest {
            assert!(!dest.exists(), "{} exists", dest.display());
        }
        for dir in [self.dir.clone(), self.journal.join(ARTIFACT_DIR)] {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries {
                let name = entry.unwrap().file_name().to_string_lossy().into_owned();
                assert!(!is_output_staging_name(&name), "a stage remains: {name}");
            }
        }
        assert!(self.artifacts().is_empty(), "{:?}", self.artifacts());
    }
}

fn view(worker: &dyn OutputSurface, id: OutputJobId) -> OutputJobView {
    worker.jobs().into_iter().find(|v| v.id == id).unwrap()
}

fn terminal(worker: &dyn OutputSurface, id: OutputJobId) -> OutputJobView {
    let mut last = None;
    wait_until("a terminal state", || {
        last = Some(view(worker, id));
        last.as_ref().unwrap().outcome.is_some()
    });
    last.unwrap()
}

fn await_state(worker: &dyn OutputSurface, id: OutputJobId, state: &str) {
    wait_until(state, || view(worker, id).state == state);
}

fn assert_valid_pdf(path: &Path, spec: fotella_print::layout::TemplateSpec) {
    assert_valid_doc(path, &layout_template(&spec).unwrap());
}

fn assert_valid_doc(path: &Path, doc: &fotella_print::layout::LayoutDocument) {
    let gov = governor();
    let permit = gov
        .admit(
            AdmissionRequest {
                peak_bytes: 8 << 20,
                mode: AdmissionMode::Shared,
            },
            &CancelToken::new(),
        )
        .unwrap();
    validate_pdf_file(path, doc, &permit, &CancelToken::new()).unwrap();
}

// ---------------------------------------------------------------- the gallery

fn gallery_config(photos: &[PathBuf], output: Arc<dyn OutputSurface>) -> gallery::Config {
    let g = governor();
    let work = tempdir("work");
    let loader = Arc::new(
        ThumbLoader::open_with_governor(&work.join("thumbs"), gallery::THUMB_EDGE, g.clone())
            .unwrap(),
    );
    gallery::Config {
        title: String::new(),
        entries: photos
            .iter()
            .map(|p| Entry {
                path: p.clone(),
                caption: String::new(),
            })
            .collect(),
        folders: Vec::new(),
        loader,
        edits: Arc::new(SidecarEdits::with_governor(g.clone())),
        workers: 1,
        metadata: Arc::new(fotella_ui::metadata::NoMetadata),
        library: None,
        smoke: false,
        root: None,
        edit_script: Vec::new(),
        prefs_path: None,
        performance: gallery::Performance::default(),
        window: None,
        snapshot: None,
        output: Some(output),
        viewer: None,
        display: Some(fotella_ui::display::DisplayConfig {
            governor: g,
            source: Arc::from(fotella_image::display::platform_source()),
            gpu: Err("the test opens no GPU device".to_string()),
        }),
    }
}

fn await_gallery_outcome(harness: &mut Harness, index: usize) -> OutputJobView {
    let until = Instant::now() + WAIT;
    loop {
        let jobs = harness.output_jobs();
        if let Some(v) = jobs.get(index) {
            if v.outcome.is_some() {
                return v.clone();
            }
        }
        assert!(Instant::now() < until, "no outcome: {jobs:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn pdf_header(path: &Path) {
    let bytes = std::fs::read(path).unwrap();
    assert!(bytes.starts_with(b"%PDF-1.7"), "{}", path.display());
    assert!(bytes.ends_with(b"%%EOF\n"), "{}", path.display());
}

#[test]
fn a_tray_to_collage_to_export_writes_a_real_file() {
    let rig = Rig::new("collage");
    let worker: Arc<dyn OutputSurface> = Arc::new(rig.worker(FakeRunner::new()));
    let mut harness = Harness::new(gallery_config(&rig.photos, worker));
    harness.select(1);
    harness.hold_selection();
    harness.select(0);
    let out = rig.dir.join("collage.pdf");
    harness.collage_export_to(&out);
    let v = await_gallery_outcome(&mut harness, 0);
    assert!(
        matches!(&v.outcome, Some(OutputOutcome::Published { path, pages: 1 }) if path == &out),
        "{v:?}"
    );
    pdf_header(&out);

    // And the scripted step, with the tray still holding the photos.
    let scripted = rig.dir.join("scripted-collage.pdf");
    let steps =
        EditStep::parse_script(&format!("collage=grid:letter:72:{}", scripted.display())).unwrap();
    for step in steps {
        harness.script_step(step);
    }
    let v = await_gallery_outcome(&mut harness, 1);
    assert_eq!(v.state, "succeeded", "{v:?}");
    let spec = fotella_ui::collage_view::collage_spec(
        fotella_ui::collage_view::mode_for("grid", 1, 2),
        PaperSize::Letter,
        72,
        2,
    );
    assert_valid_doc(
        &scripted,
        &fotella_print::collage::layout_collage(&spec).unwrap(),
    );
}

#[test]
fn b_selection_to_print_pdf_writes_a_valid_pdf_without_discovery() {
    let rig = Rig::new("print");
    let probes = Arc::new(AtomicUsize::new(0));
    let counted = probes.clone();
    let worker = OutputWorker::new(
        FakeRunner::new(),
        Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            SpoolAvailability::NotReachable {
                state: "failed".into(),
                reason: "no spooler".into(),
            }
        }),
        &rig.journal,
        rig.gov.clone(),
        None,
    );
    let out = rig.dir.join("direct.pdf");
    let id = worker.enqueue(rig.pdf_request(&out)).unwrap();
    assert_eq!(terminal(&worker, id).state, "succeeded");
    assert_eq!(
        probes.load(Ordering::SeqCst),
        0,
        "save as PDF asks no spooler"
    );
    assert_valid_pdf(
        &out,
        template_spec(
            PrintTemplate::MultiUp { rows: 1, cols: 2 },
            PaperSize::Letter,
            72,
            2,
        ),
    );

    let surface: Arc<dyn OutputSurface> = Arc::new(worker);
    let mut harness = Harness::new(gallery_config(&rig.photos, surface));
    harness.select(0);
    let modal = rig.dir.join("modal.pdf");
    harness.print_save_pdf_to(&modal);
    let v = await_gallery_outcome(&mut harness, 1);
    assert!(
        matches!(&v.outcome, Some(OutputOutcome::Published { path, .. }) if path == &modal),
        "{v:?}"
    );
    pdf_header(&modal);

    let scripted = rig.dir.join("scripted.pdf");
    harness.script_step(
        EditStep::parse_script(&format!(
            "print-pdf={}:single:letter:72",
            scripted.display()
        ))
        .unwrap()
        .remove(0),
    );
    let v = await_gallery_outcome(&mut harness, 2);
    assert_eq!(v.state, "succeeded", "{v:?}");
    assert_valid_pdf(
        &scripted,
        template_spec(PrintTemplate::Single, PaperSize::Letter, 72, 1),
    );
}

#[test]
fn a_raster_target_writes_a_real_image() {
    let rig = Rig::new("raster");
    let worker = rig.worker(FakeRunner::new());
    let out = rig.dir.join("sheet.png");
    let id = worker
        .enqueue(OutputRequest {
            sources: rig.photos.clone(),
            content: OutputContent::Print(template_spec(
                PrintTemplate::MultiUp { rows: 1, cols: 2 },
                PaperSize::Photo4x6,
                72,
                2,
            )),
            target: OutputTarget::RasterFile {
                path: out.clone(),
                format: ExportFormat::Png,
            },
        })
        .unwrap();
    let v = terminal(&worker, id);
    assert_eq!(v.state, "succeeded", "{v:?}");
    let decoded = image::open(&out).unwrap();
    assert!(decoded.width() > 0 && decoded.height() > 0);
}

// ---------------------------------------------------------------- progress, cancel

#[test]
fn c_progress_and_the_section_6_walk_are_observed() {
    let rig = Rig::new("walk");
    let gate = Arc::new(Gate::default());
    *rig.levers.hold.lock().unwrap() = Some(("rendering", gate.clone()));
    let worker = rig.worker(FakeRunner::new());
    let out = rig.dir.join("walk.pdf");
    let id = worker.enqueue(rig.pdf_request(&out)).unwrap();
    gate.await_entered();
    let v = view(&worker, id);
    assert_eq!(v.state, "rendering");
    let p = v.progress.expect("progress while rendering");
    assert!(p.total_units > 0, "{p:?}");
    assert!(state_text(&v).starts_with("rendering: "), "{v:?}");
    assert!(v.cancellable);
    gate.release();
    let v = terminal(&worker, id);
    assert_eq!(v.state, "succeeded");
    assert!(!v.cancellable);
    let seen = rig.levers.seen.lock().unwrap().clone();
    let mut walk = seen.clone();
    walk.dedup();
    assert_eq!(
        walk,
        [
            "reserving",
            "rendering",
            "flushing",
            "validating",
            "publishing"
        ],
        "{seen:?}"
    );
}

#[test]
fn c_cancel_while_queued_holds_nothing() {
    let rig = Rig::new("queued");
    let gate = Arc::new(Gate::default());
    *rig.levers.hold.lock().unwrap() = Some(("rendering", gate.clone()));
    let worker = rig.worker(FakeRunner::new());
    let first = worker
        .enqueue(rig.pdf_request(&rig.dir.join("1.pdf")))
        .unwrap();
    gate.await_entered();
    let out = rig.dir.join("2.pdf");
    let second = worker.enqueue(rig.pdf_request(&out)).unwrap();
    assert_eq!(view(&worker, second).state, "queued");
    worker.cancel(second);
    assert_eq!(
        view(&worker, second).outcome,
        Some(OutputOutcome::Cancelled)
    );
    gate.release();
    assert_eq!(terminal(&worker, first).state, "succeeded");
    assert!(!out.exists());
}

#[test]
fn c_cancel_during_reservation_ends_the_admission_wait() {
    let rig = Rig::new("reserve");
    // All but the capture's scratch, exclusively: the job's admission waits.
    let held = rig
        .gov
        .admit(
            AdmissionRequest {
                peak_bytes: BUDGET - HEADROOM,
                mode: AdmissionMode::Exclusive,
            },
            &CancelToken::new(),
        )
        .unwrap();
    let worker = rig.worker(FakeRunner::new());
    let out = rig.dir.join("reserve.pdf");
    let id = worker.enqueue(rig.pdf_request(&out)).unwrap();
    await_state(&worker, id, "reserving");
    // Still waiting well after it entered: the permit really blocks it.
    std::thread::sleep(Duration::from_millis(300));
    let v = view(&worker, id);
    assert_eq!(v.state, "reserving");
    assert!(v.cancellable);
    let at = Instant::now();
    worker.cancel(id);
    let v = terminal(&worker, id);
    assert_eq!(v.outcome, Some(OutputOutcome::Cancelled), "{v:?}");
    assert_eq!(v.state, "cancelled");
    assert!(at.elapsed() < Duration::from_secs(4), "{:?}", at.elapsed());
    drop(held);
    rig.assert_no_output(Some(&out));
}

#[test]
fn c_an_admission_wait_that_outlasts_the_timeout_refuses_visibly() {
    let rig = Rig::new("timeout");
    let held = rig
        .gov
        .admit(
            AdmissionRequest {
                peak_bytes: BUDGET - HEADROOM,
                mode: AdmissionMode::Exclusive,
            },
            &CancelToken::new(),
        )
        .unwrap();
    let worker = rig.worker(FakeRunner::new());
    let out = rig.dir.join("late.pdf");
    let id = worker.enqueue(rig.pdf_request(&out)).unwrap();
    let start = Instant::now();
    let v = terminal(&worker, id);
    assert!(start.elapsed() >= Duration::from_secs(4), "{v:?}");
    assert!(
        matches!(&v.outcome, Some(OutputOutcome::Failed { token, .. }) if token == "io"),
        "{v:?}"
    );
    drop(held);
    rig.assert_no_output(Some(&out));
}

fn cancel_at_stage(stage: &'static str) {
    let rig = Rig::new(stage);
    let gate = Arc::new(Gate::default());
    *rig.levers.hold.lock().unwrap() = Some((stage, gate.clone()));
    let worker = rig.worker(FakeRunner::new());
    let out = rig.dir.join("c.pdf");
    let id = worker.enqueue(rig.pdf_request(&out)).unwrap();
    gate.await_entered();
    let v = view(&worker, id);
    assert_eq!(v.state, stage);
    assert!(v.cancellable, "{v:?}");
    worker.cancel(id);
    gate.release();
    let v = terminal(&worker, id);
    assert_eq!(v.outcome, Some(OutputOutcome::Cancelled), "{v:?}");
    assert_eq!(v.state, "cancelled");
    rig.assert_no_output(Some(&out));
}

#[test]
fn c_cancel_during_render() {
    cancel_at_stage("rendering");
}

#[test]
fn c_cancel_during_flush() {
    cancel_at_stage("flushing");
}

#[test]
fn c_cancel_during_validation() {
    cancel_at_stage("validating");
}

#[test]
fn c_cancel_during_publishing_before_the_rename_wins() {
    cancel_at_stage("publishing");
}

#[test]
fn c_cancel_during_submission_before_the_intent() {
    let rig = Rig::new("submit");
    let gate = Arc::new(Gate::default());
    *rig.levers.before_intent.lock().unwrap() = Some(gate.clone());
    let runner = FakeRunner::new();
    let worker = rig.worker(runner.clone());
    let id = worker.enqueue(rig.spool()).unwrap();
    gate.await_entered();
    let v = view(&worker, id);
    assert_eq!(v.state, "submitting");
    assert!(v.cancellable);
    assert_eq!(rig.artifacts().len(), 1, "the validated artifact is staged");
    worker.cancel(id);
    gate.release();
    let v = terminal(&worker, id);
    assert_eq!(v.outcome, Some(OutputOutcome::Cancelled), "{v:?}");
    assert_eq!(runner.calls(), 0);
    rig.assert_no_output(None);
    // No intent was written: a restart restores nothing.
    drop(worker);
    let reopened = rig.worker(FakeRunner::new());
    assert!(reopened.jobs().is_empty());
}

#[test]
fn c_after_the_intent_a_cancel_promises_nothing() {
    let rig = Rig::new("after");
    let gate = Arc::new(Gate::default());
    *rig.levers.after_intent.lock().unwrap() = Some(gate.clone());
    let runner = FakeRunner::new();
    let worker = rig.worker(runner.clone());
    let id = worker.enqueue(rig.spool()).unwrap();
    gate.await_entered();
    assert!(!view(&worker, id).cancellable);
    worker.cancel(id);
    gate.release();
    let v = terminal(&worker, id);
    assert!(
        matches!(v.outcome, Some(OutputOutcome::Spooled { .. })),
        "{v:?}"
    );
    assert_eq!(runner.calls(), 1);
}

#[test]
fn a_cancel_after_the_rename_loses_and_reports_the_file() {
    let rig = Rig::new("loses");
    // `publish_fault(Renamed)` runs after the rename; a hold there is the
    // lost race. Use the stage hold on publishing, then cancel only once the
    // job has flipped: the file route stops offering cancel at BeforeRename.
    let gate = Arc::new(Gate::default());
    struct Late(Arc<Gate>);
    impl OutputObserver for Late {
        fn stage(&self, _stage: OutputStage) {}
        fn publish_fault(&self, checkpoint: PublishCheckpoint) -> Option<PublishFault> {
            if checkpoint == PublishCheckpoint::Renamed {
                self.0.pass();
            }
            None
        }
    }
    struct LateHook(Arc<Gate>);
    impl OutputHook for LateHook {
        fn observer(&self, _id: OutputJobId) -> Option<Box<dyn OutputObserver>> {
            Some(Box::new(Late(self.0.clone())))
        }
    }
    let worker = OutputWorker::new(
        FakeRunner::new(),
        unreachable_discovery(),
        &rig.journal,
        rig.gov.clone(),
        Some(Arc::new(LateHook(gate.clone()))),
    );
    let out = rig.dir.join("won.pdf");
    let id = worker.enqueue(rig.pdf_request(&out)).unwrap();
    gate.await_entered();
    assert!(!view(&worker, id).cancellable, "the rename has happened");
    worker.cancel(id);
    gate.release();
    let v = terminal(&worker, id);
    assert!(
        matches!(&v.outcome, Some(OutputOutcome::Published { path, .. }) if path == &out),
        "{v:?}"
    );
    pdf_header(&out);
}

#[test]
fn the_ninety_percent_validation_fault_leaves_nothing() {
    let rig = Rig::new("fault");
    *rig.levers.validation_fault.lock().unwrap() = Some(900);
    let worker = rig.worker(FakeRunner::new());
    let out = rig.dir.join("fault.pdf");
    let id = worker.enqueue(rig.pdf_request(&out)).unwrap();
    let v = terminal(&worker, id);
    assert!(
        matches!(&v.outcome, Some(OutputOutcome::Failed { token, .. }) if token == "validation_failed"),
        "{v:?}"
    );
    rig.assert_no_output(Some(&out));
}

// ---------------------------------------------------------------- outcomes

#[test]
fn d_each_outcome_is_shown_as_itself() {
    // Published.
    let rig = Rig::new("published");
    let worker = rig.worker(FakeRunner::new());
    let out = rig.dir.join("ok.pdf");
    let id = worker.enqueue(rig.pdf_request(&out)).unwrap();
    let published = terminal(&worker, id).outcome.unwrap();
    assert!(
        matches!(&published, OutputOutcome::Published { path, pages: 1 } if path == &out),
        "{published:?}"
    );
    assert!(outcome_text(&published).starts_with("Published: "));

    // Unconfirmed: the file exists and the directory sync did not confirm.
    let rig = Rig::new("unconfirmed");
    rig.levers.renamed_fault.store(true, Ordering::SeqCst);
    let worker = rig.worker(FakeRunner::new());
    let out = rig.dir.join("maybe.pdf");
    let id = worker.enqueue(rig.pdf_request(&out)).unwrap();
    let unconfirmed = terminal(&worker, id).outcome.unwrap();
    assert!(
        matches!(&unconfirmed, OutputOutcome::Unconfirmed { path, reason, .. } if path == &out && !reason.is_empty()),
        "{unconfirmed:?}"
    );
    assert!(outcome_text(&unconfirmed).starts_with("Unconfirmed: "));
    assert!(out.is_file());
    assert_eq!(view(&worker, id).state, "succeeded");

    // Spooled.
    let rig = Rig::new("spooled");
    let runner = FakeRunner::new();
    let worker = rig.worker(runner.clone());
    let id = worker.enqueue(rig.spool()).unwrap();
    let spooled = terminal(&worker, id).outcome.unwrap();
    assert!(
        matches!(&spooled, OutputOutcome::Spooled { queue, job_id, .. } if queue == "office" && job_id == "office-7"),
        "{spooled:?}"
    );
    assert!(outcome_text(&spooled).starts_with("Sent to office"));
    assert_eq!(runner.calls(), 1);
    assert!(rig.artifacts().is_empty(), "an acknowledged artifact goes");

    // Unknown.
    let rig = Rig::new("unknown");
    let runner = FakeRunner::answering(SpoolAttempt::Unknown {
        reason: "worker response unavailable".into(),
    });
    let worker = rig.worker(runner.clone());
    let id = worker.enqueue(rig.spool()).unwrap();
    let v = terminal(&worker, id);
    assert_eq!(v.state, "unknown");
    let unknown = v.outcome.unwrap();
    assert!(matches!(&unknown, OutputOutcome::Unknown { queue, .. } if queue == "office"));
    assert!(outcome_text(&unknown).starts_with("Unknown: this may or may not have printed"));
    assert_eq!(rig.artifacts().len(), 1, "a running submit may read it");

    // A refusal is a failure with its token, and not any of those.
    let rig = Rig::new("refused");
    let worker = rig.worker(FakeRunner::answering(SpoolAttempt::Refused {
        reason: "lp failed".into(),
    }));
    let id = worker.enqueue(rig.spool()).unwrap();
    let refused = terminal(&worker, id).outcome.unwrap();
    assert!(
        matches!(&refused, OutputOutcome::Failed { token, .. } if token == "spool_failed"),
        "{refused:?}"
    );
    assert!(rig.artifacts().is_empty());
}

#[test]
fn an_existing_destination_is_refused_with_its_bytes_untouched() {
    let rig = Rig::new("exists");
    let worker = rig.worker(FakeRunner::new());
    let out = rig.dir.join("there.pdf");
    std::fs::write(&out, b"precious").unwrap();
    let id = worker.enqueue(rig.pdf_request(&out)).unwrap();
    let v = terminal(&worker, id);
    assert!(
        matches!(&v.outcome, Some(OutputOutcome::Failed { token, .. }) if token == "destination_exists"),
        "{v:?}"
    );
    assert_eq!(std::fs::read(&out).unwrap(), b"precious");
}

#[test]
fn input_limits_and_capture_failures_refuse_and_queue_nothing() {
    let rig = Rig::new("limits");
    let worker = rig.worker(FakeRunner::new());
    let many: Vec<PathBuf> = (0..65).map(|i| rig.dir.join(format!("{i}.png"))).collect();
    let refused = worker.enqueue(OutputRequest {
        content: OutputContent::Print(template_spec(
            PrintTemplate::Single,
            PaperSize::Letter,
            72,
            65,
        )),
        sources: many,
        target: OutputTarget::PdfFile {
            path: rig.dir.join("many.pdf"),
        },
    });
    assert!(refused.is_err(), "{refused:?}");
    let refused = worker.enqueue(OutputRequest {
        sources: vec![rig.dir.join("missing.png")],
        content: OutputContent::Print(template_spec(
            PrintTemplate::Single,
            PaperSize::Letter,
            72,
            1,
        )),
        target: OutputTarget::PdfFile {
            path: rig.dir.join("missing.pdf"),
        },
    });
    assert!(refused.is_err(), "{refused:?}");
    let refused = worker.enqueue(OutputRequest {
        sources: rig.photos.clone(),
        content: OutputContent::Print(template_spec(
            PrintTemplate::Single,
            PaperSize::Letter,
            9999,
            2,
        )),
        target: OutputTarget::PdfFile {
            path: rig.dir.join("dpi.pdf"),
        },
    });
    assert!(refused.is_err(), "{refused:?}");
    assert!(worker.jobs().is_empty());
}

#[test]
fn the_edit_record_is_captured_at_enqueue() {
    let plain = Rig::new("plain");
    let edited = Rig::new("edited");
    SidecarEdits::with_governor(governor())
        .save_record(
            &edited.photos[0],
            &StackRecord::V2(FloatStack::from_ops([Op::Exposure(1.5)]).unwrap()),
        )
        .unwrap();
    let run = |rig: &Rig| {
        let worker = rig.worker(FakeRunner::new());
        let out = rig.dir.join("o.pdf");
        let id = worker.enqueue(rig.pdf_request(&out)).unwrap();
        let v = terminal(&worker, id);
        assert_eq!(v.state, "succeeded", "{v:?}");
        std::fs::read(&out).unwrap()
    };
    assert_ne!(
        run(&plain),
        run(&edited),
        "the sidecar's edit reached the page"
    );
}

fn jpeg(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    image::RgbImage::from_fn(300, 200, |x, y| {
        image::Rgb([(x / 2) as u8 + 40, (y / 2) as u8 + 40, 90])
    })
    .save_with_format(&path, image::ImageFormat::Jpeg)
    .unwrap();
    path
}

/// One photo on a 4x6 page, as the page's RGB pixels.
fn print_page(rig: &Rig, source: &Path, gov: &MemoryGovernor, name: &str) -> OutputJobPage {
    let worker = OutputWorker::new(
        FakeRunner::new(),
        unreachable_discovery(),
        &rig.journal,
        gov.clone(),
        None,
    );
    let out = rig.dir.join(name);
    let id = worker
        .enqueue(OutputRequest {
            sources: vec![source.to_path_buf()],
            content: OutputContent::Print(template_spec(
                PrintTemplate::Single,
                PaperSize::Photo4x6,
                100,
                1,
            )),
            target: OutputTarget::RasterFile {
                path: out.clone(),
                format: ExportFormat::Png,
            },
        })
        .unwrap();
    match terminal(&worker, id).outcome.unwrap() {
        OutputOutcome::Published { .. } => {
            OutputJobPage::Pixels(image::open(&out).unwrap().to_rgb8().into_raw())
        }
        OutputOutcome::Failed { token, .. } => OutputJobPage::Refused(token),
        other => panic!("{other:?}"),
    }
}

enum OutputJobPage {
    Pixels(Vec<u8>),
    Refused(String),
}

fn pixels(page: OutputJobPage) -> Vec<u8> {
    match page {
        OutputJobPage::Pixels(p) => p,
        OutputJobPage::Refused(t) => panic!("refused: {t}"),
    }
}

/// Mean and largest per-channel difference in 8 bit levels.
fn deltas(a: &[u8], b: &[u8]) -> (f64, u8) {
    assert_eq!(a.len(), b.len());
    let mut sum = 0u64;
    let mut max = 0u8;
    for (x, y) in a.iter().zip(b) {
        let d = x.abs_diff(*y);
        sum += u64::from(d);
        max = max.max(d);
    }
    (sum as f64 / a.len() as f64, max)
}

#[test]
fn a_version_1_edit_saved_by_the_real_store_prints_as_its_export() {
    use fotella_edit::EditStack;
    use fotella_ui::edit::MetadataChoice;

    let rig = Rig::new("v1");
    let photo_dir = rig.dir.join("edited");
    std::fs::create_dir_all(&photo_dir).unwrap();
    let edited = jpeg(&photo_dir, "edited.jpg");
    let plain_dir = rig.dir.join("plain");
    std::fs::create_dir_all(&plain_dir).unwrap();
    let plain = jpeg(&plain_dir, "plain.jpg");

    // The plain tools' path: `save` stores a version 1 record for a JPEG.
    let store = SidecarEdits::with_governor(governor());
    let stack = EditStack::from_ops([Op::Exposure(1.0)]).unwrap();
    store.save(&edited, &stack).unwrap();
    assert!(
        matches!(store.load_record(&edited).unwrap(), StackRecord::V1(_)),
        "the premise: a JPEG's plain edit is stored as version 1"
    );

    let unedited_page = pixels(print_page(&rig, &plain, &rig.gov, "plain.png"));
    let edited_page = pixels(print_page(&rig, &edited, &rig.gov, "edited.png"));
    let (mean_edit, _) = deltas(&unedited_page, &edited_page);
    assert!(mean_edit > 10.0, "the edit reached the page: {mean_edit}");

    // The export of the same record, printed with no record of its own, goes
    // through the same resample. The export is a JPEG, so a small loss remains.
    let exported = store
        .export(&edited, &stack, MetadataChoice::Strip)
        .unwrap();
    let export_dir = rig.dir.join("export");
    std::fs::create_dir_all(&export_dir).unwrap();
    let moved = export_dir.join("moved.jpg");
    std::fs::copy(&exported, &moved).unwrap();
    let export_page = pixels(print_page(&rig, &moved, &rig.gov, "export.png"));
    let (mean, max) = deltas(&edited_page, &export_page);
    println!("print against export: mean {mean:.3}, max {max}");
    assert!(mean <= 1.0 && max <= 8, "mean {mean}, max {max}");
    assert_eq!(rig.gov.snapshot().active_bytes, 0, "every lease came back");
}

#[test]
fn a_version_1_edit_that_does_not_fit_refuses_with_memory_refused() {
    use fotella_edit::EditStack;

    let rig = Rig::new("v1-small");
    let big = rig.dir.join("big.png");
    image::RgbImage::from_pixel(3000, 2000, image::Rgb([9, 99, 199]))
        .save_with_format(&big, image::ImageFormat::Png)
        .unwrap();
    SidecarEdits::with_governor(governor())
        .save(&big, &EditStack::from_ops([Op::Exposure(1.0)]).unwrap())
        .unwrap();
    // 24 MB of RGBA needs 384 MB for the renderer; 64 MiB cannot hold that.
    let small = MemoryGovernor::new(64 << 20).unwrap();
    match print_page(&rig, &big, &small, "big-out.png") {
        OutputJobPage::Refused(token) => assert_eq!(token, "memory_refused"),
        OutputJobPage::Pixels(_) => panic!("printed past the budget"),
    }
    assert_eq!(small.snapshot().active_bytes, 0);
}

#[test]
fn a_source_changed_before_the_intent_refuses_with_no_intent() {
    let rig = Rig::new("changed");
    let target = rig.photos[0].clone();
    *rig.levers.before_intent_do.lock().unwrap() = Some(Box::new(move || {
        let mut bytes = std::fs::read(&target).unwrap();
        let last = bytes.len() - 20;
        bytes[last] ^= 0xFF;
        std::fs::write(&target, bytes).unwrap();
    }));
    let runner = FakeRunner::new();
    let worker = rig.worker(runner.clone());
    let id = worker.enqueue(rig.spool()).unwrap();
    let v = terminal(&worker, id);
    assert!(
        matches!(&v.outcome, Some(OutputOutcome::Failed { token, .. }) if token == "source_changed"),
        "{v:?}"
    );
    assert_eq!(runner.calls(), 0);
    rig.assert_no_output(None);
    drop(worker);
    assert!(rig.worker(FakeRunner::new()).jobs().is_empty());
}

// ---------------------------------------------------------------- the journal

fn intent_then_drop(rig: &Rig, runner: Arc<FakeRunner>) -> OutputJobId {
    let gate = Arc::new(Gate::default());
    *rig.levers.after_intent.lock().unwrap() = Some(gate.clone());
    let worker = rig.worker(runner.clone());
    let id = worker.enqueue(rig.spool()).unwrap();
    gate.await_entered();
    drop(worker);
    // The dropped worker is a dead process: this submit must never happen.
    *rig.levers.after_intent.lock().unwrap() = None;
    gate.release();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(runner.calls(), 0);
    id
}

#[test]
fn e_an_intent_with_no_outcome_comes_back_unknown_and_is_not_resubmitted() {
    let rig = Rig::new("restart");
    let first = FakeRunner::new();
    let id = intent_then_drop(&rig, first.clone());
    assert!(rig.journal.join(JOURNAL_FILE).is_file());

    let second = FakeRunner::new();
    let worker = rig.worker(second.clone());
    let jobs = worker.jobs();
    assert_eq!(jobs.len(), 1, "{jobs:?}");
    assert_eq!(jobs[0].id, id);
    assert_eq!(jobs[0].state, "unknown");
    assert!(!jobs[0].cancellable);
    assert!(matches!(
        jobs[0].outcome,
        Some(OutputOutcome::Unknown { .. })
    ));
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(first.calls(), 0);
    assert_eq!(second.calls(), 0, "no automatic retry");

    // New ids stay above restored ones.
    let new = worker
        .enqueue(rig.pdf_request(&rig.dir.join("next.pdf")))
        .unwrap();
    assert!(new.0 > id.0);
}

#[test]
fn e_a_returned_unknown_also_survives_restart() {
    let rig = Rig::new("unknown-restart");
    let runner = FakeRunner::answering(SpoolAttempt::Unknown {
        reason: "lost".into(),
    });
    let worker = rig.worker(runner.clone());
    let id = worker.enqueue(rig.spool()).unwrap();
    terminal(&worker, id);
    drop(worker);
    let reopened = rig.worker(runner.clone());
    let v = view(&reopened, id);
    assert!(
        matches!(&v.outcome, Some(OutputOutcome::Unknown { reason, .. }) if reason == "lost"),
        "{v:?}"
    );
    assert_eq!(runner.calls(), 1);
}

#[test]
fn e_a_resolved_job_does_not_come_back() {
    let rig = Rig::new("resolved");
    let worker = rig.worker(FakeRunner::new());
    let id = worker.enqueue(rig.spool()).unwrap();
    terminal(&worker, id);
    drop(worker);
    assert!(rig.worker(FakeRunner::new()).jobs().is_empty());
}

#[test]
fn e_a_torn_final_record_is_tolerated() {
    let rig = Rig::new("torn");
    let id = intent_then_drop(&rig, FakeRunner::new());
    let path = rig.journal.join(JOURNAL_FILE);
    let before = std::fs::read(&path).unwrap();
    // A record cut short: a length that promises more than the file holds.
    let mut torn = before.clone();
    torn.extend_from_slice(&[200, 0, 0, 0, 1, 2, 3]);
    std::fs::write(&path, &torn).unwrap();

    let runner = FakeRunner::answering(SpoolAttempt::Unknown {
        reason: "again".into(),
    });
    let worker = rig.worker(runner);
    assert_eq!(view(&worker, id).state, "unknown");
    assert!(worker.journal_error().is_none());
    // The first append repairs the tail, and the new record then reads back.
    let retry = worker.retry_unknown(id, DuplicateRiskAccepted).unwrap();
    terminal(&worker, retry);
    drop(worker);
    let reopened = rig.worker(FakeRunner::new());
    assert!(reopened.journal_error().is_none());
    assert!(reopened.jobs().iter().any(|v| v.id == retry));
}

#[test]
fn e_a_corrupt_journal_is_set_aside_whole_and_file_output_works() {
    // WI-06: a frame that fits and fails its check is corruption. The file is
    // renamed and kept byte for byte, a fresh journal starts, and nothing is
    // submitted on open.
    let rig = Rig::new("corrupt");
    intent_then_drop(&rig, FakeRunner::new());
    let path = rig.journal.join(JOURNAL_FILE);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[20] ^= 0xFF;
    // A later record makes the bad one not final.
    let good = bytes.clone();
    bytes.extend_from_slice(&good[8..]);
    std::fs::write(&path, &bytes).unwrap();

    let runner = FakeRunner::new();
    let worker = rig.worker(runner.clone());
    assert!(
        worker.journal_error().is_none(),
        "{:?}",
        worker.journal_error()
    );
    let notice = worker.journal_notice().expect("one notice");
    assert_eq!(
        std::fs::read(&notice.preserved).unwrap(),
        bytes,
        "the corrupt file is kept untouched"
    );
    assert!(notice
        .preserved
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with(&format!("{JOURNAL_FILE}.corrupt-")));
    let out = rig.dir.join("still.pdf");
    let id = worker.enqueue(rig.pdf_request(&out)).unwrap();
    assert_eq!(terminal(&worker, id).state, "succeeded");
    assert_eq!(runner.calls(), 0);
}

#[test]
fn check_unknown_only_a_positive_match_changes_the_outcome() {
    let rig = Rig::new("check");
    let id = intent_then_drop(&rig, FakeRunner::new());
    let runner = FakeRunner::new();
    let worker = rig.worker(runner.clone());

    worker.check_unknown(id).unwrap();
    assert_eq!(
        view(&worker, id).state,
        "unknown",
        "absence is not evidence"
    );

    *runner.lookup.lock().unwrap() = SpoolLookup::LookupFailed("no ipptool".into());
    assert!(worker.check_unknown(id).is_err());
    assert_eq!(view(&worker, id).state, "unknown");

    *runner.lookup.lock().unwrap() = SpoolLookup::Found {
        job_id: "office-9".into(),
        state: "ipp-state:5".into(),
    };
    worker.check_unknown(id).unwrap();
    let v = view(&worker, id);
    assert_eq!(v.state, "succeeded");
    assert!(
        matches!(&v.outcome, Some(OutputOutcome::Spooled { job_id, .. }) if job_id == "office-9"),
        "{v:?}"
    );
    assert_eq!(runner.lookups.load(Ordering::SeqCst), 3);
    assert_eq!(runner.calls(), 0, "a check never submits");

    drop(worker);
    assert!(
        rig.worker(FakeRunner::new()).jobs().is_empty(),
        "the outcome record persisted"
    );
}

#[test]
fn retry_is_the_only_path_new_nonce_new_intent_naming_the_job() {
    let rig = Rig::new("retry");
    let id = intent_then_drop(&rig, FakeRunner::new());
    let runner = FakeRunner::new();
    let worker = rig.worker(runner.clone());
    let old_nonce = match view(&worker, id).outcome {
        Some(OutputOutcome::Unknown { nonce, .. }) => nonce,
        other => panic!("{other:?}"),
    };

    let retry = worker.retry_unknown(id, DuplicateRiskAccepted).unwrap();
    assert_ne!(retry, id);
    let v = terminal(&worker, retry);
    let new_nonce = match &v.outcome {
        Some(OutputOutcome::Spooled { nonce, .. }) => nonce.clone(),
        other => panic!("{other:?}"),
    };
    assert_ne!(new_nonce, old_nonce);
    assert_eq!(runner.calls(), 1);
    assert_eq!(runner.requests.lock().unwrap()[0].nonce, new_nonce);
    // The first job's outcome stays what it was: something may have printed.
    assert_eq!(view(&worker, id).state, "unknown");
    assert!(
        worker.retry_unknown(id, DuplicateRiskAccepted).is_err(),
        "one retry per job"
    );
    assert_eq!(runner.calls(), 1);

    // The intent names the job it retries, which survives a restart: the
    // original stays refused for a second retry.
    drop(worker);
    let reopened = rig.worker(runner.clone());
    assert_eq!(reopened.jobs().len(), 1);
    assert!(reopened.retry_unknown(id, DuplicateRiskAccepted).is_err());
    assert_eq!(runner.calls(), 1);
}

#[test]
fn a_retry_refuses_when_the_artifact_changed() {
    let rig = Rig::new("artifact");
    let id = intent_then_drop(&rig, FakeRunner::new());
    let artifact = rig.artifacts().remove(0);
    let runner = FakeRunner::new();
    let worker = rig.worker(runner.clone());
    std::fs::write(&artifact, b"not what was validated").unwrap();
    let retry = worker.retry_unknown(id, DuplicateRiskAccepted).unwrap();
    let v = terminal(&worker, retry);
    assert!(
        matches!(&v.outcome, Some(OutputOutcome::Failed { token, .. }) if token == "validation_failed"),
        "{v:?}"
    );
    assert_eq!(runner.calls(), 0);
}

// ---------------------------------------------------------------- the band route

#[derive(Default)]
struct FakeGdi {
    calls: Mutex<Vec<String>>,
    bytes: AtomicUsize,
}

impl FakeGdi {
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
    fn note(&self, name: &str) {
        self.calls.lock().unwrap().push(name.to_owned());
    }
}

impl Gdi for FakeGdi {
    type Dc = ();
    fn create(&self, _queue: &str) -> Result<(), String> {
        self.note("create");
        Ok(())
    }
    fn start_doc(&self, _: &mut (), nonce: &str, _: Option<&str>) -> Result<u32, String> {
        self.note(&format!("start_doc:{nonce}"));
        Ok(41)
    }
    fn start_page(&self, _: &mut ()) -> Result<(), String> {
        self.note("start_page");
        Ok(())
    }
    fn band(&self, _: &mut (), _: u32, _: u32, _: u32, _: u32, dib: &[u8]) -> Result<(), String> {
        self.bytes.fetch_add(dib.len(), Ordering::SeqCst);
        Ok(())
    }
    fn end_page(&self, _: &mut ()) -> Result<(), String> {
        self.note("end_page");
        Ok(())
    }
    fn end_doc(&self, _: &mut ()) -> Result<(), String> {
        self.note("end_doc");
        Ok(())
    }
    fn abort(&self, _: &mut ()) {
        self.note("abort");
    }
    fn delete(&self, _: ()) {
        self.note("delete");
    }
    fn lookup(&self, _: &str, _: &str) -> SpoolLookup {
        SpoolLookup::NotFound
    }
}

fn band_worker(rig: &Rig, gdi: Arc<FakeGdi>) -> OutputWorker {
    OutputWorker::with_options(OutputWorkerOptions {
        runner: Arc::new(GdiLookupRunner(gdi.clone())),
        discovery: unreachable_discovery(),
        journal_dir: rig.journal.clone(),
        governor: rig.gov.clone(),
        hook: Some(Arc::new(LeverHook(rig.levers.clone()))),
        raster: Some(Arc::new(GdiRaster(gdi))),
        submit_deadline: Duration::from_secs(60),
        lookup_deadline: Duration::from_secs(5),
        raster_output: None,
    })
}

#[test]
fn the_band_route_sends_bands_with_the_nonce_and_keeps_no_file() {
    let rig = Rig::new("bands");
    let gdi = Arc::new(FakeGdi::default());
    let worker = band_worker(&rig, gdi.clone());
    let id = worker.enqueue(rig.spool()).unwrap();
    let v = terminal(&worker, id);
    let nonce = match &v.outcome {
        Some(OutputOutcome::Spooled { nonce, job_id, .. }) => {
            assert_eq!(job_id, "41");
            nonce.clone()
        }
        other => panic!("{other:?}"),
    };
    let calls = gdi.calls();
    assert!(calls.contains(&format!("start_doc:{nonce}")), "{calls:?}");
    assert!(calls.contains(&"end_doc".to_owned()), "{calls:?}");
    assert!(!calls.contains(&"abort".to_owned()), "{calls:?}");
    assert!(gdi.bytes.load(Ordering::SeqCst) > 0);
    assert!(rig.artifacts().is_empty());
    assert_eq!(rig.gov.snapshot().active_bytes, 0, "the permit came back");
}

#[test]
fn the_band_route_aborts_and_journals_source_changed_after_the_intent() {
    let rig = Rig::new("bands-changed");
    let target = rig.photos[1].clone();
    *rig.levers.after_intent_do.lock().unwrap() = Some(Box::new(move || {
        let mut bytes = std::fs::read(&target).unwrap();
        let last = bytes.len() - 20;
        bytes[last] ^= 0xFF;
        std::fs::write(&target, bytes).unwrap();
    }));
    let gdi = Arc::new(FakeGdi::default());
    let worker = band_worker(&rig, gdi.clone());
    let id = worker.enqueue(rig.spool()).unwrap();
    let v = terminal(&worker, id);
    assert!(
        matches!(&v.outcome, Some(OutputOutcome::Failed { token, .. }) if token == "source_changed"),
        "{v:?}"
    );
    let calls = gdi.calls();
    assert!(calls.contains(&"abort".to_owned()), "{calls:?}");
    assert!(!calls.contains(&"end_doc".to_owned()), "{calls:?}");
    // The outcome is journalled, so a restart does not call it unknown.
    drop(worker);
    let reopened = band_worker(&rig, Arc::new(FakeGdi::default()));
    assert!(reopened.jobs().is_empty(), "{:?}", reopened.jobs());
}

#[test]
fn the_band_route_refuses_cancelled_during_admission() {
    let rig = Rig::new("bands-reserve");
    let held = rig
        .gov
        .admit(
            AdmissionRequest {
                peak_bytes: BUDGET - HEADROOM,
                mode: AdmissionMode::Exclusive,
            },
            &CancelToken::new(),
        )
        .unwrap();
    let gdi = Arc::new(FakeGdi::default());
    let worker = band_worker(&rig, gdi.clone());
    let id = worker.enqueue(rig.spool()).unwrap();
    await_state(&worker, id, "reserving");
    std::thread::sleep(Duration::from_millis(100));
    worker.cancel(id);
    let v = terminal(&worker, id);
    assert_eq!(v.outcome, Some(OutputOutcome::Cancelled), "{v:?}");
    assert!(gdi.calls().is_empty(), "{:?}", gdi.calls());
    drop(held);
    drop(worker);
    assert!(band_worker(&rig, gdi).jobs().is_empty(), "no intent");
}

#[test]
fn jobs_does_not_block_while_a_job_is_held() {
    let rig = Rig::new("nonblocking");
    let gate = Arc::new(Gate::default());
    *rig.levers.hold.lock().unwrap() = Some(("validating", gate.clone()));
    let worker = rig.worker(FakeRunner::new());
    let id = worker
        .enqueue(rig.pdf_request(&rig.dir.join("n.pdf")))
        .unwrap();
    gate.await_entered();
    let at = Instant::now();
    for _ in 0..100 {
        let _ = worker.jobs();
    }
    assert!(at.elapsed() < Duration::from_secs(2), "{:?}", at.elapsed());
    gate.release();
    terminal(&worker, id);
}
