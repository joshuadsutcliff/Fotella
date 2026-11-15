//! The P6A-I4 end-to-end gate: the production `OutputWorker` from request to
//! bytes, the gallery in front of it, and the real-queue receipt.
//!
//! Every test but `real_queue_receipt` injects its spooler, so a green run
//! needs no printer and certifies no queue. Contract:
//! `docs/2026-11-06-phase-6a-print-contract.md`, sections 5, 6, 8, 11, 15 to 17.
//! Fixtures are written at runtime.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fotella_app::edits::SidecarEdits;
use fotella_app::output_worker::{
    availability_from, Discover, JournalFault, OutputHook, OutputWorker, OutputWorkerOptions,
    ARTIFACT_DIR, JOURNAL_FILE,
};
use fotella_app::thumbs::ThumbLoader;
use fotella_core::cancel::{AdmissionMode, AdmissionRequest};
use fotella_core::durable::{is_output_staging_name, PublishCheckpoint, PublishFault};
use fotella_core::platform_capability::{print_spool_report, PrintOutcome};
use fotella_core::{CancelToken, MemoryGovernor};
use fotella_export::ExportFormat;
use fotella_print::collage::layout_collage;
use fotella_print::layout::{
    layout_template, page_px, LayoutDocument, PaperSize, PrintTemplate, TemplateSpec,
};
use fotella_print::spool::{SpoolAttempt, SpoolLookup, SpoolRequest, SpoolRunner};
use fotella_print::{validate_pdf_file, OutputObserver, OutputStage, SpoolJobReceipt};
use fotella_ui::collage_view::{collage_spec, mode_for};
use fotella_ui::edit::EditStep;
use fotella_ui::gallery::{self, Entry, Harness};
use fotella_ui::print_view::{
    outcome_text, spool_request, template_spec, DuplicateRiskAccepted, OutputContent, OutputJobId,
    OutputJobView, OutputOutcome, OutputRequest, OutputSurface, OutputTarget, SpoolAvailability,
};

const BUDGET: u64 = 512 << 20;
const WAIT: Duration = Duration::from_secs(120);
/// How long a test watches for something that must not happen.
const QUIET: Duration = Duration::from_millis(150);

const RED: [u8; 3] = [220, 30, 30];
const GREEN: [u8; 3] = [30, 200, 60];
const BLUE: [u8; 3] = [30, 50, 220];
const YELLOW: [u8; 3] = [230, 210, 40];
const PURPLE: [u8; 3] = [140, 40, 170];

fn governor() -> MemoryGovernor {
    MemoryGovernor::new(BUDGET).unwrap()
}

fn tempdir(name: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("fotella-p6a-i4-{name}-{n}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

fn solid(dir: &Path, name: &str, colour: [u8; 3]) -> PathBuf {
    let path = dir.join(name);
    image::RgbImage::from_pixel(120, 90, image::Rgb(colour))
        .save_with_format(&path, image::ImageFormat::Png)
        .unwrap();
    path
}

/// Four flat quadrants, so a flip or a swap of the photo shows.
fn quadrants(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    image::RgbImage::from_fn(120, 90, |x, y| {
        image::Rgb(match (x < 60, y < 45) {
            (true, true) => RED,
            (false, true) => GREEN,
            (true, false) => BLUE,
            (false, false) => YELLOW,
        })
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

/// A spooler with a script, a call count and an optional hang.
#[derive(Default)]
struct Runner {
    calls: AtomicUsize,
    requests: Mutex<Vec<SpoolRequest>>,
    /// Answers in order. When empty, every submit is acknowledged.
    script: Mutex<VecDeque<SpoolAttempt>>,
    lookup: Mutex<Option<SpoolLookup>>,
    lookups: AtomicUsize,
    /// A submit that does not return until the test says so.
    hang: Mutex<Option<Arc<Gate>>>,
}

impl Runner {
    fn answering(script: Vec<SpoolAttempt>) -> Arc<Runner> {
        Arc::new(Runner {
            script: Mutex::new(script.into()),
            ..Runner::default()
        })
    }
    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
    fn lookups(&self) -> usize {
        self.lookups.load(Ordering::SeqCst)
    }
    fn set_lookup(&self, answer: SpoolLookup) {
        *self.lookup.lock().unwrap() = Some(answer);
    }
    fn nonces(&self) -> Vec<String> {
        let requests = self.requests.lock().unwrap();
        requests.iter().map(|r| r.nonce.clone()).collect()
    }
}

impl SpoolRunner for Runner {
    fn submit(&self, job: &SpoolRequest, _deadline: Duration) -> SpoolAttempt {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.requests.lock().unwrap().push(job.clone());
        assert!(job.file.is_file(), "the artifact exists during the submit");
        let hang = self.hang.lock().unwrap().clone();
        if let Some(gate) = hang {
            gate.pass();
        }
        self.script
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| acknowledged(job, "7"))
    }
    fn lookup(&self, _queue: &str, _nonce: &str, _deadline: Duration) -> SpoolLookup {
        self.lookups.fetch_add(1, Ordering::SeqCst);
        let answer = self.lookup.lock().unwrap().clone();
        answer.unwrap_or(SpoolLookup::NotFound)
    }
}

fn acknowledged(job: &SpoolRequest, id: &str) -> SpoolAttempt {
    SpoolAttempt::Acknowledged(SpoolJobReceipt {
        queue_name: job.queue.clone(),
        job_id: format!("{}-{id}", job.queue),
        nonce: job.nonce.clone(),
    })
}

fn unknown(reason: &str) -> SpoolAttempt {
    SpoolAttempt::Unknown {
        reason: reason.into(),
    }
}

fn no_spooler() -> Discover {
    Arc::new(|| SpoolAvailability::NotReachable {
        state: "failed".into(),
        reason: "no spooler in this test".into(),
    })
}

fn office() -> Discover {
    Arc::new(|| SpoolAvailability::Reachable {
        destinations: vec!["office".into()],
        default: Some("office".into()),
    })
}

/// The per-job levers a test pulls.
#[derive(Default)]
struct Levers {
    hold: Mutex<Option<(&'static str, Arc<Gate>)>>,
    hold_checkpoint: Mutex<Option<(PublishCheckpoint, Arc<Gate>)>>,
    before_intent_do: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    validation_fault: Mutex<Option<u32>>,
    /// One entry per journal append, in order. When empty, appends succeed.
    journal_faults: Mutex<VecDeque<Option<JournalFault>>>,
}

struct Hooked(Arc<Levers>);

impl OutputObserver for Hooked {
    fn stage(&self, stage: OutputStage) {
        let name = match stage {
            OutputStage::Reserving => "reserving",
            OutputStage::Rendering(_) => "rendering",
            OutputStage::Flushing => "flushing",
            OutputStage::Validating => "validating",
            OutputStage::Publishing => "publishing",
        };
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
        let gate = {
            let hold = self.0.hold_checkpoint.lock().unwrap();
            hold.as_ref()
                .filter(|(at, _)| *at == checkpoint)
                .map(|(_, gate)| gate.clone())
        };
        if let Some(gate) = gate {
            gate.pass();
        }
        None
    }
}

struct LeverHook(Arc<Levers>);

impl OutputHook for LeverHook {
    fn observer(&self, _id: OutputJobId) -> Option<Box<dyn OutputObserver>> {
        Some(Box::new(Hooked(self.0.clone())))
    }
    fn before_intent(&self, _id: OutputJobId) {
        let act = self.0.before_intent_do.lock().unwrap().take();
        if let Some(act) = act {
            act();
        }
    }
    fn journal_fault(&self) -> Option<JournalFault> {
        self.0.journal_faults.lock().unwrap().pop_front().flatten()
    }
}

struct Rig {
    /// Only the sources live here. Jobs write to `out`.
    dir: PathBuf,
    /// Where file jobs write, listed whole by the tests.
    out: PathBuf,
    journal: PathBuf,
    photos: Vec<PathBuf>,
    levers: Arc<Levers>,
    gov: MemoryGovernor,
}

impl Rig {
    fn new(name: &str) -> Rig {
        let dir = tempdir(name);
        let journal = dir.join("library");
        let out = dir.join("out");
        std::fs::create_dir_all(&journal).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        let photos = vec![quadrants(&dir, "a.png"), solid(&dir, "b.png", PURPLE)];
        Rig {
            dir,
            out,
            journal,
            photos,
            levers: Arc::new(Levers::default()),
            gov: governor(),
        }
    }
    fn worker_with(&self, runner: Arc<dyn SpoolRunner>, discovery: Discover) -> OutputWorker {
        OutputWorker::new(
            runner,
            discovery,
            &self.journal,
            self.gov.clone(),
            Some(Arc::new(LeverHook(self.levers.clone()))),
        )
    }
    fn worker(&self, runner: Arc<dyn SpoolRunner>) -> OutputWorker {
        self.worker_with(runner, no_spooler())
    }
    fn multi_up(&self) -> TemplateSpec {
        template_spec(
            PrintTemplate::MultiUp { rows: 1, cols: 2 },
            PaperSize::Letter,
            72,
            self.photos.len(),
        )
    }
    fn pdf_request(&self, out: &Path) -> OutputRequest {
        OutputRequest {
            sources: self.photos.clone(),
            content: OutputContent::Print(self.multi_up()),
            target: OutputTarget::PdfFile {
                path: out.to_path_buf(),
            },
        }
    }
    fn spool(&self) -> OutputRequest {
        spool_request(self.multi_up(), &self.photos, "office")
    }
    /// Every name in the output directory, sorted.
    fn out_listing(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.out)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
    fn artifacts(&self) -> Vec<PathBuf> {
        match std::fs::read_dir(self.journal.join(ARTIFACT_DIR)) {
            Ok(dir) => dir.map(|e| e.unwrap().path()).collect(),
            Err(_) => Vec::new(),
        }
    }
    fn assert_no_stage_in_artifacts(&self) {
        for artifact in self.artifacts() {
            let name = artifact.file_name().unwrap().to_string_lossy().into_owned();
            assert!(!is_output_staging_name(&name), "a stage remains: {name}");
        }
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

fn failed_token(v: &OutputJobView) -> &str {
    match &v.outcome {
        Some(OutputOutcome::Failed { token, .. }) => token,
        other => panic!("not a failure: {other:?} in {v:?}"),
    }
}

fn nonce_of(v: &OutputJobView) -> String {
    match &v.outcome {
        Some(OutputOutcome::Unknown { nonce, .. } | OutputOutcome::Spooled { nonce, .. }) => {
            nonce.clone()
        }
        other => panic!("no nonce: {other:?}"),
    }
}

fn assert_unknown(worker: &dyn OutputSurface, id: OutputJobId) {
    let v = view(worker, id);
    assert_eq!(v.state, "unknown", "{v:?}");
    assert!(
        matches!(v.outcome, Some(OutputOutcome::Unknown { .. })),
        "{v:?}"
    );
    assert!(!v.cancellable, "{v:?}");
}

fn assert_valid_doc(path: &Path, doc: &LayoutDocument) {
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

// ---------------------------------------------------------------- reading a PDF

/// One page as the file states it. The writer's format is one uncompressed
/// image per page (contract section 16), and this reader shares no code with it.
struct PdfPage {
    media: (f32, f32),
    width: usize,
    height: usize,
    rgb: Vec<u8>,
}

impl PdfPage {
    fn pixel(&self, x: usize, y: usize) -> [u8; 3] {
        let at = (y * self.width + x) * 3;
        [self.rgb[at], self.rgb[at + 1], self.rgb[at + 2]]
    }
}

fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    hay[from..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|at| at + from)
}

/// The number after the first `key` at or after `from`.
fn number_after(bytes: &[u8], key: &[u8], from: usize) -> f32 {
    number_at(bytes, find(bytes, key, from).unwrap() + key.len())
}

fn number_at(bytes: &[u8], start: usize) -> f32 {
    let end = start
        + bytes[start..]
            .iter()
            .position(|b| !(b.is_ascii_digit() || *b == b'.'))
            .unwrap();
    std::str::from_utf8(&bytes[start..end])
        .unwrap()
        .parse()
        .unwrap()
}

fn read_pdf(path: &Path) -> Vec<PdfPage> {
    let bytes = std::fs::read(path).unwrap();
    assert!(bytes.starts_with(b"%PDF-1.7"), "{}", path.display());
    let count = number_after(&bytes, b"/Count ", 0) as usize;
    let mut pages = Vec::new();
    let mut at = 0;
    while let Some(page) = find(&bytes, b"/Type /Page /Parent", at) {
        let media_at = find(&bytes, b"/MediaBox [0 0 ", page).unwrap() + 15;
        let w = number_at(&bytes, media_at);
        let h_at = find(&bytes, b" ", media_at).unwrap() + 1;
        let h = number_at(&bytes, h_at);
        let image = find(&bytes, b"/Subtype /Image", page).unwrap();
        let width = number_after(&bytes, b"/Width ", image) as usize;
        let height = number_after(&bytes, b"/Height ", image) as usize;
        let length = number_after(&bytes, b"/Length ", image) as usize;
        assert_eq!(length, width * height * 3, "uncompressed RGB8");
        let start = find(&bytes, b"stream\n", image).unwrap() + 7;
        pages.push(PdfPage {
            media: (w, h),
            width,
            height,
            rgb: bytes[start..start + length].to_vec(),
        });
        at = start + length;
    }
    assert_eq!(pages.len(), count, "/Count against the pages in the file");
    pages
}

fn near(a: [u8; 3], b: [u8; 3], tolerance: u8) -> bool {
    a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= tolerance)
}

fn count_near(rgb: &[u8], colour: [u8; 3], tolerance: u8) -> usize {
    rgb.as_chunks::<3>()
        .0
        .iter()
        .filter(|p| near(**p, colour, tolerance))
        .count()
}

// ---------------------------------------------------------------- 1, 2, 3: real files

/// `paper` at 100 DPI: a real validated file whose page has the paper's
/// `/MediaBox`, with each quadrant of the source where `Contain` puts it.
fn single_print_on(paper: PaperSize) {
    const DPI: u32 = 100;
    let rig = Rig::new("single");
    let worker = rig.worker(Arc::new(Runner::default()));
    let out = rig.out.join("single.pdf");
    let spec = template_spec(PrintTemplate::Single, paper, DPI, 1);
    let id = worker
        .enqueue(OutputRequest {
            sources: vec![rig.photos[0].clone()],
            content: OutputContent::Print(spec.clone()),
            target: OutputTarget::PdfFile { path: out.clone() },
        })
        .unwrap();
    let v = terminal(&worker, id);
    assert!(
        matches!(&v.outcome, Some(OutputOutcome::Published { path, pages: 1 }) if path == &out),
        "{v:?}"
    );
    assert_valid_doc(&out, &layout_template(&spec).unwrap());

    let pages = read_pdf(&out);
    assert_eq!(pages.len(), 1);
    let page = &pages[0];
    let (pw, ph) = paper.size_pt();
    assert!((page.media.0 - pw).abs() <= 0.01, "{:?}", page.media);
    assert!((page.media.1 - ph).abs() <= 0.01, "{:?}", page.media);
    let (pxw, pxh) = page_px(pw, ph, DPI);
    assert_eq!((page.width as u32, page.height as u32), (pxw, pxh));

    // Margins are 36 pt. The 4:3 photo fills the slot's width and is centred.
    let px = |pt: f32| (pt * DPI as f32 / 72.0) as usize;
    let (slot_w, slot_h) = (pw - 72.0, ph - 72.0);
    let scale = (slot_w / 120.0).min(slot_h / 90.0);
    let (photo_w, photo_h) = (120.0 * scale, 90.0 * scale);
    let (left, top) = ((pw - photo_w) / 2.0, (ph - photo_h) / 2.0);
    let sample = |fx: f32, fy: f32| page.pixel(px(left + photo_w * fx), px(top + photo_h * fy));
    for (fx, fy, colour) in [
        (0.25, 0.25, RED),
        (0.75, 0.25, GREEN),
        (0.25, 0.75, BLUE),
        (0.75, 0.75, YELLOW),
    ] {
        let got = sample(fx, fy);
        assert!(near(got, colour, 3), "at {fx},{fy}: {got:?} for {colour:?}");
    }
    assert!(near(page.pixel(2, 2), [255, 255, 255], 0), "the margin");
    // Most of the photo's area is its own colours, so one lucky sample cannot pass.
    let photo_px = px(photo_w) * px(photo_h);
    for colour in [RED, GREEN, BLUE, YELLOW] {
        let n = count_near(&page.rgb, colour, 3);
        assert!(n * 5 > photo_px, "{colour:?}: {n} of {photo_px}");
    }
}

#[test]
fn single_print_is_a_real_pdf_holding_the_sources_pixels() {
    single_print_on(PaperSize::Letter);
    single_print_on(PaperSize::A4);
}

fn contact_sheet(rig: &Rig, sources: &[PathBuf], captions: bool, out: &Path) -> Vec<PdfPage> {
    let spec = template_spec(
        PrintTemplate::ContactSheet {
            rows: 2,
            cols: 2,
            show_captions: captions,
        },
        PaperSize::Letter,
        100,
        sources.len(),
    );
    let worker = rig.worker(Arc::new(Runner::default()));
    let id = worker
        .enqueue(OutputRequest {
            sources: sources.to_vec(),
            content: OutputContent::Print(spec.clone()),
            target: OutputTarget::PdfFile {
                path: out.to_path_buf(),
            },
        })
        .unwrap();
    let v = terminal(&worker, id);
    assert!(
        matches!(&v.outcome, Some(OutputOutcome::Published { pages: 2, .. })),
        "{v:?}"
    );
    assert_valid_doc(out, &layout_template(&spec).unwrap());
    read_pdf(out)
}

/// E12: a `ContactSheet` request through the real worker publishes a real PDF
/// with file-name captions and a title band on every page.
#[test]
fn contact_sheet_request_writes_a_titled_pdf_with_file_name_captions() {
    use fotella_print::contact::ContactSheetSpec;
    let rig = Rig::new("contact-titled");
    let colours = [RED, GREEN, BLUE, YELLOW, PURPLE];
    let sources: Vec<PathBuf> = colours
        .iter()
        .enumerate()
        .map(|(i, c)| solid(&rig.dir, &format!("s{i}.png"), *c))
        .collect();
    let base = |title: Option<&str>| ContactSheetSpec {
        base: template_spec(
            PrintTemplate::ContactSheet {
                rows: 2,
                cols: 2,
                show_captions: true,
            },
            PaperSize::A4,
            100,
            sources.len(),
        ),
        title: title.map(str::to_owned),
    };
    let mut pages = Vec::new();
    for (name, title) in [("titled.pdf", Some("Holiday")), ("plain.pdf", None)] {
        let out = rig.out.join(name);
        let worker = rig.worker(Arc::new(Runner::default()));
        let id = worker
            .enqueue(OutputRequest {
                sources: sources.clone(),
                content: OutputContent::ContactSheet(base(title)),
                target: OutputTarget::PdfFile { path: out.clone() },
            })
            .unwrap();
        let v = terminal(&worker, id);
        assert!(
            matches!(&v.outcome, Some(OutputOutcome::Published { pages: 2, .. })),
            "{v:?}"
        );
        pages.push(read_pdf(&out));
    }
    let (titled, plain) = (&pages[0], &pages[1]);
    assert_eq!((titled.len(), plain.len()), (2, 2));
    assert!((titled[0].media.0 - 595.2756).abs() <= 0.01);
    // Top band, inside the 36 pt margin: ink with a title, blank without.
    let band_ink = |p: &PdfPage| {
        let px = |pt: f32| (pt * 100.0 / 72.0) as usize;
        let mut n = 0;
        for y in px(36.0)..px(60.0) {
            for x in px(36.0)..px(300.0) {
                if p.pixel(x, y) != [255, 255, 255] {
                    n += 1;
                }
            }
        }
        n
    };
    for page in titled {
        assert!(band_ink(page) > 30, "the title is on the page");
    }
    assert_eq!(band_ink(&plain[0]), 0, "no title, no band ink");
}

#[test]
fn contact_sheet_pages_follow_rows_by_cols_and_captions_reach_the_page() {
    let rig = Rig::new("contact");
    let colours = [RED, GREEN, BLUE, YELLOW, PURPLE];
    let sources: Vec<PathBuf> = colours
        .iter()
        .enumerate()
        .map(|(i, c)| solid(&rig.dir, &format!("s{i}.png"), *c))
        .collect();
    let with = contact_sheet(&rig, &sources, true, &rig.out.join("with.pdf"));
    let without = contact_sheet(&rig, &sources, false, &rig.out.join("without.pdf"));

    // 5 sources at 2 x 2: two pages, the first four on the first page.
    assert_eq!(with.len(), 2);
    for colour in &colours[..4] {
        assert!(count_near(&with[0].rgb, *colour, 3) > 1000, "{colour:?}");
        assert_eq!(count_near(&with[1].rgb, *colour, 3), 0, "{colour:?}");
    }
    assert!(count_near(&with[1].rgb, PURPLE, 3) > 1000);
    assert_eq!(count_near(&with[0].rgb, PURPLE, 3), 0);

    // Captions: the strip at the bottom of each laid out slot has grey or
    // darker text on the sheet with captions, and is blank on the one without.
    // A digit's antialiased stem at 100 DPI measured 129 to 165 at its darkest.
    let doc = layout_template(&template_spec(
        PrintTemplate::ContactSheet {
            rows: 2,
            cols: 2,
            show_captions: true,
        },
        PaperSize::Letter,
        100,
        5,
    ))
    .unwrap();
    let px = |pt: f32| (pt * 100.0 / 72.0) as usize;
    // A slot's rectangle is inside the printable area, past the 36 pt margins.
    let ink_in_strip = |page: &PdfPage, slot: [f32; 4]| {
        let rect = [slot[0] + 36.0, slot[1] + 36.0, slot[2], slot[3]];
        let top = rect[1] + rect[3] - fotella_print::layout::CAPTION_HEIGHT_PT;
        let mut ink = 0;
        for y in px(top)..px(rect[1] + rect[3]) {
            for x in px(rect[0])..px(rect[0] + rect[2]) {
                if page.pixel(x, y).iter().all(|c| *c < 200) {
                    ink += 1;
                }
            }
        }
        ink
    };
    let mut slots = 0;
    for (index, layout) in doc.pages.iter().enumerate() {
        for slot in &layout.slots {
            assert!(slot.caption.is_some(), "{slot:?}");
            slots += 1;
            let rect = slot.rect_pt;
            assert!(ink_in_strip(&with[index], rect) > 0, "{slot:?}");
            assert_eq!(ink_in_strip(&without[index], rect), 0, "{slot:?}");
        }
    }
    assert_eq!(slots, 5);
}

#[test]
fn collage_export_writes_a_pdf_and_a_raster_holding_the_sources() {
    let rig = Rig::new("collage");
    let spec = collage_spec(mode_for("grid", 1, 2), PaperSize::Letter, 100, 2);
    let worker = rig.worker(Arc::new(Runner::default()));

    let pdf = rig.out.join("collage.pdf");
    let id = worker
        .enqueue(OutputRequest {
            sources: rig.photos.clone(),
            content: OutputContent::Collage(spec.clone()),
            target: OutputTarget::PdfFile { path: pdf.clone() },
        })
        .unwrap();
    let v = terminal(&worker, id);
    assert!(
        matches!(&v.outcome, Some(OutputOutcome::Published { path, pages: 1 }) if path == &pdf),
        "{v:?}"
    );
    assert_valid_doc(&pdf, &layout_collage(&spec).unwrap());
    let pages = read_pdf(&pdf);
    assert_eq!(pages.len(), 1);
    assert!((pages[0].media.0 - 612.0).abs() <= 0.01);
    assert!((pages[0].media.1 - 792.0).abs() <= 0.01);
    for colour in [RED, GREEN, BLUE, YELLOW, PURPLE] {
        assert!(count_near(&pages[0].rgb, colour, 3) > 1000, "{colour:?}");
    }

    let png = rig.out.join("collage.png");
    let id = worker
        .enqueue(OutputRequest {
            sources: rig.photos.clone(),
            content: OutputContent::Collage(spec),
            target: OutputTarget::RasterFile {
                path: png.clone(),
                format: ExportFormat::Png,
            },
        })
        .unwrap();
    let v = terminal(&worker, id);
    assert!(
        matches!(&v.outcome, Some(OutputOutcome::Published { path, pages: 1 }) if path == &png),
        "{v:?}"
    );
    let decoded = image::open(&png).unwrap().to_rgb8();
    assert_eq!(decoded.dimensions(), page_px(612.0, 792.0, 100));
    for colour in [RED, GREEN, BLUE, YELLOW, PURPLE] {
        assert!(count_near(decoded.as_raw(), colour, 3) > 1000, "{colour:?}");
    }
    assert_eq!(rig.out_listing(), ["collage.pdf", "collage.png"]);
}

// ---------------------------------------------------------------- 4, 5, 6: refusals

#[test]
fn an_existing_destination_refuses_with_its_bytes_and_directory_untouched() {
    let rig = Rig::new("exists");
    let worker = rig.worker(Arc::new(Runner::default()));
    let out = rig.out.join("there.pdf");
    std::fs::write(&out, b"DO_NOT_CLOBBER").unwrap();
    let id = worker.enqueue(rig.pdf_request(&out)).unwrap();
    let v = terminal(&worker, id);
    assert_eq!(failed_token(&v), "destination_exists", "{v:?}");
    assert_eq!(std::fs::read(&out).unwrap(), b"DO_NOT_CLOBBER");
    assert_eq!(rig.out_listing(), ["there.pdf"], "no stage file");
}

#[test]
fn a_validator_failure_at_ninety_percent_leaves_an_empty_directory() {
    let rig = Rig::new("fault");
    *rig.levers.validation_fault.lock().unwrap() = Some(900);
    let worker = rig.worker(Arc::new(Runner::default()));
    let out = rig.out.join("fault.pdf");
    let id = worker.enqueue(rig.pdf_request(&out)).unwrap();
    let v = terminal(&worker, id);
    assert_eq!(failed_token(&v), "validation_failed", "{v:?}");
    assert!(!out.exists());
    assert_eq!(
        rig.out_listing(),
        Vec::<String>::new(),
        "neither file nor stage"
    );
}

/// A PNG whose header reads and whose pixel data stops halfway.
fn truncated_png(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    let noise = image::RgbImage::from_fn(200, 150, |x, y| {
        let v = x
            .wrapping_mul(2654435761)
            .wrapping_add(y.wrapping_mul(40503))
            >> 8;
        image::Rgb([v as u8, (v >> 8) as u8, (v >> 16) as u8])
    });
    noise
        .save_with_format(&path, image::ImageFormat::Png)
        .unwrap();
    let bytes = std::fs::read(&path).unwrap();
    std::fs::write(&path, &bytes[..bytes.len() / 2]).unwrap();
    path
}

#[test]
fn a_corrupt_source_fails_its_job_and_the_same_worker_completes_the_next() {
    let rig = Rig::new("corrupt");
    let bad = truncated_png(&rig.dir, "bad.png");
    let worker = rig.worker(Arc::new(Runner::default()));
    let spec = template_spec(PrintTemplate::Single, PaperSize::Letter, 72, 1);
    let dest = rig.out.join("bad.pdf");
    let id = worker
        .enqueue(OutputRequest {
            sources: vec![bad],
            content: OutputContent::Print(spec),
            target: OutputTarget::PdfFile { path: dest.clone() },
        })
        .unwrap();
    let v = terminal(&worker, id);
    assert_eq!(failed_token(&v), "source_decode", "{v:?}");
    assert_eq!(
        rig.out_listing(),
        Vec::<String>::new(),
        "no output, no stage"
    );

    let good = rig.out.join("good.pdf");
    let id = worker.enqueue(rig.pdf_request(&good)).unwrap();
    let v = terminal(&worker, id);
    assert!(
        matches!(&v.outcome, Some(OutputOutcome::Published { path, .. }) if path == &good),
        "{v:?}"
    );
    assert_valid_doc(&good, &layout_template(&rig.multi_up()).unwrap());
    assert_eq!(rig.out_listing(), ["good.pdf"]);
}

/// Grow the file without touching its pixels, so the only thing that can
/// refuse it is the change itself and not a decode failure.
fn touch_source(path: &Path) {
    let mut bytes = std::fs::read(path).unwrap();
    bytes.extend_from_slice(b"changed after enqueue");
    std::fs::write(path, bytes).unwrap();
}

#[test]
fn a_source_changed_after_enqueue_fails_with_no_output() {
    // The file route: held before rendering, changed, released.
    let rig = Rig::new("changed-file");
    let gate = Arc::new(Gate::default());
    *rig.levers.hold.lock().unwrap() = Some(("reserving", gate.clone()));
    let worker = rig.worker(Arc::new(Runner::default()));
    let out = rig.out.join("changed.pdf");
    let id = worker.enqueue(rig.pdf_request(&out)).unwrap();
    gate.await_entered();
    touch_source(&rig.photos[1]);
    gate.release();
    let v = terminal(&worker, id);
    assert_eq!(failed_token(&v), "source_changed", "{v:?}");
    assert_eq!(rig.out_listing(), Vec::<String>::new());

    // The spool route: changed at the last moment before the intent.
    let rig = Rig::new("changed-spool");
    let target = rig.photos[0].clone();
    *rig.levers.before_intent_do.lock().unwrap() = Some(Box::new(move || touch_source(&target)));
    let runner = Arc::new(Runner::default());
    let worker = rig.worker(runner.clone());
    let id = worker.enqueue(rig.spool()).unwrap();
    let v = terminal(&worker, id);
    assert_eq!(failed_token(&v), "source_changed", "{v:?}");
    assert_eq!(runner.calls(), 0);
    assert!(rig.artifacts().is_empty(), "{:?}", rig.artifacts());
    drop(worker);
    assert!(
        rig.worker(runner).jobs().is_empty(),
        "no intent was written"
    );
}

// ---------------------------------------------------------------- 7: discovery

/// What each discovery variant must become. No wildcard: a new `PrintOutcome`
/// variant stops this compiling until a test case covers it. `None` is the one
/// variant that does not disable Print.
///
/// A report that is not `Available` has lost its `PrintOutcome`, so
/// `availability_from` can only say `unavailable` for those.
fn expected_state(outcome: &PrintOutcome) -> Option<&'static str> {
    match outcome {
        PrintOutcome::Reachable { .. } => None,
        PrintOutcome::ReachableNoDestinations => Some("reachable_no_destinations"),
        PrintOutcome::MissingClient {
            endpoint: Some(_), ..
        } => Some("missing_client"),
        PrintOutcome::MissingClient { endpoint: None, .. }
        | PrintOutcome::Unsupported { .. }
        | PrintOutcome::Denied { .. }
        | PrintOutcome::Failed { .. }
        | PrintOutcome::NotProbed { .. } => Some("unavailable"),
    }
}

fn non_reachable_outcomes() -> Vec<(PrintOutcome, &'static str)> {
    vec![
        (
            PrintOutcome::ReachableNoDestinations,
            "The print system lists no printers",
        ),
        (
            PrintOutcome::Unsupported {
                detail: "no mechanism here".into(),
            },
            "no mechanism here",
        ),
        (
            PrintOutcome::MissingClient {
                endpoint: Some("/run/cups/cups.sock".into()),
                detail: "lpstat is not installed".into(),
            },
            "lpstat is not installed",
        ),
        (
            PrintOutcome::MissingClient {
                endpoint: None,
                detail: "nothing answered".into(),
            },
            "nothing answered",
        ),
        (
            PrintOutcome::Denied {
                operation: "EnumPrinters".into(),
                message: "access is denied".into(),
            },
            "access is denied",
        ),
        (
            PrintOutcome::Failed {
                operation: "lpstat".into(),
                code: Some(1),
                message: "the scheduler is down".into(),
            },
            "the scheduler is down",
        ),
        (
            PrintOutcome::NotProbed {
                detail: "a network CUPS_SERVER".into(),
            },
            "a network CUPS_SERVER",
        ),
    ]
}

#[test]
fn every_non_reachable_discovery_disables_print_with_its_reason_and_save_still_writes() {
    let rig = Rig::new("discovery");
    let keys: Vec<&str> = non_reachable_outcomes()
        .iter()
        .map(|(o, _)| o.key())
        .collect();
    for key in [
        "reachable_no_destinations",
        "unsupported",
        "missing_client",
        "denied",
        "failed",
        "not_probed",
    ] {
        assert!(keys.contains(&key), "no case for {key}");
    }
    for (index, (outcome, shows)) in non_reachable_outcomes().into_iter().enumerate() {
        let state = expected_state(&outcome).expect("a non-reachable variant");
        let available = availability_from(print_spool_report("test-endpoint", outcome.clone()));
        let SpoolAvailability::NotReachable {
            state: got,
            reason: why,
        } = available.clone()
        else {
            panic!("{outcome:?} became {available:?}");
        };
        assert_eq!(got, state, "{outcome:?}");
        assert!(why.contains(shows), "{outcome:?}: {why}");

        let runner = Arc::new(Runner::default());
        let answer = available.clone();
        let surface: Arc<dyn OutputSurface> =
            Arc::new(rig.worker_with(runner.clone(), Arc::new(move || answer.clone())));
        let mut harness = Harness::new(gallery_config(&rig.photos, surface.clone()));
        harness.select(0);
        let actions = harness.print_discovered().expect("the modal opened");
        assert!(actions.save, "{outcome:?}");
        assert!(!actions.print, "{outcome:?}");
        assert_eq!(actions.print_reason, why, "{outcome:?}");

        // Pressing Print anyway queues nothing and says why.
        harness.print_send();
        assert!(surface.jobs().is_empty(), "{outcome:?}");
        assert_eq!(
            harness.print_notice().as_deref(),
            Some(format!("Print is off: {why}").as_str())
        );
        assert_eq!(runner.calls(), 0);

        let out = rig.out.join(format!("state-{index}.pdf"));
        harness.print_save_pdf_to(&out);
        let v = terminal(&*surface, surface.jobs()[0].id);
        assert!(
            matches!(&v.outcome, Some(OutputOutcome::Published { path, .. }) if path == &out),
            "{outcome:?}: {v:?}"
        );
        let saved = read_pdf(&out);
        assert_eq!(saved.len(), 1);
        assert!(count_near(&saved[0].rgb, RED, 3) > 1000, "{outcome:?}");
        assert_eq!(runner.calls(), 0);
    }
}

// ---------------------------------------------------------------- 8: no silent retry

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

/// `(id, retry_of, nonce)` of each intent on disk. Read here from the frame
/// layout the worker documents, so the assertion does not trust its decoder.
fn journal_intents(journal_dir: &Path) -> Vec<(u64, Option<u64>, String)> {
    const CHECK_LEN: usize = 16;
    let u64_at = |b: &[u8], at: usize| u64::from_le_bytes(b[at..at + 8].try_into().unwrap());
    let u32_at = |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
    let bytes = std::fs::read(journal_dir.join(JOURNAL_FILE)).unwrap();
    assert_eq!(&bytes[..7], b"FOTOUTJ");
    let mut intents = Vec::new();
    let mut at = 8;
    while at < bytes.len() {
        let len = u32_at(&bytes, at) as usize;
        let payload = &bytes[at + 4..at + 4 + len];
        if payload[0] == 1 {
            // Kind, id, retry_of, copies, utc, hash, then queue and nonce.
            let id = u64_at(payload, 1);
            let retry_of = Some(u64_at(payload, 9)).filter(|v| *v != 0);
            let queue_at = 1 + 8 + 8 + 4 + 8 + 32;
            let nonce_at = queue_at + 4 + u32_at(payload, queue_at) as usize;
            let nonce_len = u32_at(payload, nonce_at) as usize;
            let nonce = &payload[nonce_at + 4..nonce_at + 4 + nonce_len];
            intents.push((id, retry_of, String::from_utf8(nonce.to_vec()).unwrap()));
        }
        at += 4 + len + CHECK_LEN;
    }
    intents
}

#[test]
fn an_unknown_print_cannot_become_a_duplicate_without_the_retry_dialog() {
    let rig = Rig::new("no-silent-retry");
    let runner = Runner::answering(vec![unknown("the response was lost")]);
    let worker = Arc::new(rig.worker_with(runner.clone(), office()));
    let surface: Arc<dyn OutputSurface> = worker.clone();

    // The UI's own Print button sends the job.
    let mut harness = Harness::new(gallery_config(&rig.photos, surface.clone()));
    harness.select(0);
    let actions = harness.print_discovered().expect("the modal opened");
    assert!(actions.print, "{actions:?}");
    harness.print_send();
    let id = surface.jobs()[0].id;
    terminal(&*surface, id);
    assert_unknown(&*surface, id);
    let old_nonce = nonce_of(&view(&*surface, id));
    assert_eq!(runner.calls(), 1);

    // Waiting and polling submit nothing.
    for _ in 0..20 {
        let _ = harness.output_jobs();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(runner.calls(), 1, "waiting");

    // A check with an absent or failed lookup changes nothing and submits nothing.
    runner.set_lookup(SpoolLookup::NotFound);
    worker.check_unknown(id).unwrap();
    assert_unknown(&*surface, id);
    runner.set_lookup(SpoolLookup::LookupFailed("no ipptool".into()));
    assert!(worker.check_unknown(id).is_err());
    assert_unknown(&*surface, id);
    assert_eq!(runner.calls(), 1, "check_unknown");

    // A reopen from the journal: still unknown, and nothing is sent.
    drop(harness);
    drop(surface);
    let unshared = Arc::try_unwrap(worker).ok();
    drop(unshared);
    std::thread::sleep(QUIET);
    let worker = Arc::new(rig.worker_with(runner.clone(), office()));
    let surface: Arc<dyn OutputSurface> = worker.clone();
    assert_unknown(&*surface, id);
    std::thread::sleep(QUIET);
    assert_eq!(runner.calls(), 1, "reopen");

    // The gallery's script and message paths, short of the dialog's confirm.
    let mut harness = Harness::new(gallery_config(&rig.photos, surface.clone()));
    let _ = harness.output_jobs();
    for step in EditStep::parse_script("cancel-output,output-wait").unwrap() {
        harness.script_step(step);
    }
    runner.set_lookup(SpoolLookup::NotFound);
    let before = runner.lookups();
    let _ = harness.output_jobs();
    harness.output_check(id);
    wait_until("the check", || runner.lookups() == before + 1);
    harness.output_checked(id, Ok(()));
    harness.output_retry_confirm(id);
    harness.output_retry_ask(id);
    harness.output_retry_cancel();
    harness.output_retry_confirm(id);
    harness.output_retry_ask(id);
    harness.output_retry_confirm(OutputJobId(id.0 + 1000));
    let _ = harness.output_jobs();
    std::thread::sleep(QUIET);
    assert_eq!(runner.calls(), 1, "no path short of the confirm submits");
    assert_eq!(journal_intents(&rig.journal).len(), 1);

    // The dialog's confirm: one more submit, with a new nonce, and an intent
    // naming the job it retries, on disk before that submit returned.
    harness.output_retry_ask(id);
    harness.output_retry_confirm(id);
    assert!(harness.output_notice().starts_with("Printing again as job"));
    wait_until("the retry", || runner.calls() == 2);
    let jobs = surface.jobs();
    let retry = jobs.iter().find(|v| v.id != id).expect("the retry job").id;
    let v = terminal(&*surface, retry);
    assert!(
        matches!(v.outcome, Some(OutputOutcome::Spooled { .. })),
        "{v:?}"
    );
    let new_nonce = nonce_of(&v);
    assert_ne!(new_nonce, old_nonce);
    assert_eq!(runner.nonces(), [old_nonce.clone(), new_nonce.clone()]);
    assert_eq!(
        journal_intents(&rig.journal),
        [(id.0, None, old_nonce), (retry.0, Some(id.0), new_nonce),]
    );
    assert_unknown(&*surface, id);

    // A second retry of the same job is refused, through the dialog, directly
    // and after a restart.
    let _ = harness.output_jobs();
    harness.output_retry_ask(id);
    harness.output_retry_confirm(id);
    assert!(
        harness.output_notice().starts_with("Print again failed"),
        "{}",
        harness.output_notice()
    );
    assert!(worker.retry_unknown(id, DuplicateRiskAccepted).is_err());
    std::thread::sleep(QUIET);
    assert_eq!(runner.calls(), 2);
    drop(harness);
    drop(surface);
    drop(worker);
    let reopened = rig.worker_with(runner.clone(), office());
    assert_unknown(&reopened, id);
    assert!(reopened.retry_unknown(id, DuplicateRiskAccepted).is_err());
    std::thread::sleep(QUIET);
    assert_eq!(runner.calls(), 2);
}

// ---------------------------------------------------------------- R5: spool races

/// A spooler whose internal work outlives the submit call: the deadline passes
/// with no answer, then the work succeeds while nobody is listening.
#[derive(Default)]
struct LateRunner {
    calls: AtomicUsize,
    deadlines: Mutex<Vec<Duration>>,
    go: Arc<Gate>,
    accepted: Arc<Mutex<Option<String>>>,
}

impl SpoolRunner for LateRunner {
    fn submit(&self, job: &SpoolRequest, deadline: Duration) -> SpoolAttempt {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.deadlines.lock().unwrap().push(deadline);
        let (tx, rx) = mpsc::channel();
        let (go, accepted, job) = (self.go.clone(), self.accepted.clone(), job.clone());
        std::thread::spawn(move || {
            go.pass();
            // It reads the artifact only now, after the worker has its answer.
            let bytes = std::fs::read(&job.file).expect("an unknown job keeps its artifact");
            assert!(bytes.starts_with(b"%PDF"));
            *accepted.lock().unwrap() = Some("office-41".to_owned());
            let _ = tx.send(acknowledged(&job, "41"));
        });
        rx.recv_timeout(deadline)
            .unwrap_or_else(|e| SpoolAttempt::Unknown {
                reason: format!("worker response unavailable: {e}"),
            })
    }
    fn lookup(&self, _queue: &str, _nonce: &str, _deadline: Duration) -> SpoolLookup {
        match self.accepted.lock().unwrap().clone() {
            Some(job_id) => SpoolLookup::Found {
                job_id,
                state: "ipp-state:5".into(),
            },
            None => SpoolLookup::NotFound,
        }
    }
}

#[test]
fn race_a_late_acknowledgement_is_resolved_only_by_a_found_lookup() {
    let rig = Rig::new("late");
    let runner = Arc::new(LateRunner::default());
    let deadline = Duration::from_millis(50);
    let worker = OutputWorker::with_options(OutputWorkerOptions {
        runner: runner.clone(),
        discovery: no_spooler(),
        journal_dir: rig.journal.clone(),
        governor: rig.gov.clone(),
        hook: None,
        raster: None,
        submit_deadline: deadline,
        lookup_deadline: Duration::from_secs(5),
        raster_output: None,
    });
    let id = worker.enqueue(rig.spool()).unwrap();
    terminal(&worker, id);
    assert_unknown(&worker, id);
    assert_eq!(*runner.deadlines.lock().unwrap(), [deadline]);

    // Before the work lands the lookup is absent, and absence decides nothing.
    worker.check_unknown(id).unwrap();
    assert_unknown(&worker, id);

    // The work lands after the deadline. The job does not hear of it.
    runner.go.release();
    wait_until("the late acceptance", || {
        runner.accepted.lock().unwrap().is_some()
    });
    std::thread::sleep(QUIET);
    assert_unknown(&worker, id);

    // Only the positive match resolves it, and it stays resolved.
    worker.check_unknown(id).unwrap();
    let v = view(&worker, id);
    assert_eq!(v.state, "succeeded", "{v:?}");
    assert!(
        matches!(&v.outcome, Some(OutputOutcome::Spooled { job_id, .. }) if job_id == "office-41"),
        "{v:?}"
    );
    assert!(worker.retry_unknown(id, DuplicateRiskAccepted).is_err());
    assert_eq!(runner.calls.load(Ordering::SeqCst), 1);
    drop(worker);
    let reopened = rig.worker(Arc::new(Runner::default()));
    assert!(reopened.jobs().is_empty(), "{:?}", reopened.jobs());
}

#[test]
fn race_an_absent_lookup_never_resolves_a_job() {
    let rig = Rig::new("absent");
    let runner = Runner::answering(vec![unknown("no answer")]);
    let worker = rig.worker(runner.clone());
    let id = worker.enqueue(rig.spool()).unwrap();
    terminal(&worker, id);
    for _ in 0..5 {
        worker.check_unknown(id).unwrap();
        assert_unknown(&worker, id);
    }
    assert_eq!(runner.lookups(), 5);
    assert_eq!(runner.calls(), 1);
    assert_eq!(rig.artifacts().len(), 1, "a retry may still need it");
    rig.assert_no_stage_in_artifacts();
    drop(worker);
    assert_unknown(&rig.worker(runner.clone()), id);
    assert_eq!(runner.calls(), 1);
}

/// The limit this states: once a job is past its intent, a cancel cannot
/// promise that nothing printed. A spooler that has accepted a job may print
/// it whatever Fotella does next, so `cancellable` is false, the cancel has no
/// effect on the submit, and the outcome reports what the spooler said.
#[test]
fn race_a_hung_submit_cannot_be_cancelled_after_the_intent() {
    let rig = Rig::new("hung");
    let gate = Arc::new(Gate::default());
    let runner = Arc::new(Runner::default());
    *runner.hang.lock().unwrap() = Some(gate.clone());
    let worker = rig.worker(runner.clone());
    let id = worker.enqueue(rig.spool()).unwrap();
    gate.await_entered();
    let v = view(&worker, id);
    assert_eq!(v.state, "submitting", "{v:?}");
    assert!(!v.cancellable, "the intent is on disk: {v:?}");
    assert_eq!(journal_intents(&rig.journal).len(), 1);

    worker.cancel(id);
    std::thread::sleep(QUIET);
    let v = view(&worker, id);
    assert_eq!(v.state, "submitting", "the cancel changed nothing: {v:?}");
    assert!(v.outcome.is_none(), "{v:?}");

    gate.release();
    let v = terminal(&worker, id);
    assert!(
        matches!(v.outcome, Some(OutputOutcome::Spooled { .. })),
        "the spooler accepted it, so the outcome says so: {v:?}"
    );
    assert_eq!(runner.calls(), 1);
}

#[test]
fn race_a_blocked_runner_leaves_jobs_and_the_queue_answering() {
    let rig = Rig::new("blocked");
    let gate = Arc::new(Gate::default());
    let runner = Arc::new(Runner::default());
    *runner.hang.lock().unwrap() = Some(gate.clone());
    let worker = rig.worker(runner.clone());
    let id = worker.enqueue(rig.spool()).unwrap();
    gate.await_entered();

    let at = Instant::now();
    for _ in 0..100 {
        assert_eq!(view(&worker, id).state, "submitting");
    }
    // Neither action applies to a job with no outcome, and neither waits.
    assert!(worker.check_unknown(id).is_err());
    assert!(worker.retry_unknown(id, DuplicateRiskAccepted).is_err());
    // A job behind it waits its turn, and a cancel of that one still wins.
    let out = rig.out.join("behind.pdf");
    let behind = worker.enqueue(rig.pdf_request(&out)).unwrap();
    assert_eq!(view(&worker, behind).state, "queued");
    worker.cancel(behind);
    assert_eq!(
        view(&worker, behind).outcome,
        Some(OutputOutcome::Cancelled)
    );
    assert!(at.elapsed() < Duration::from_secs(30), "{:?}", at.elapsed());
    assert_eq!(runner.lookups(), 0);
    assert_eq!(runner.calls(), 1);

    gate.release();
    terminal(&worker, id);
    assert!(!out.exists());
}

// ---------------------------------------------------------------- R1: the rename

/// The contract's winning case: a cancel that is in before the last token
/// check, the one after `Validated`, leaves no output and no stage.
#[test]
fn r1_a_cancel_before_the_last_token_check_wins_with_no_output() {
    let rig = Rig::new("r1-wins");
    let gate = Arc::new(Gate::default());
    *rig.levers.hold.lock().unwrap() = Some(("publishing", gate.clone()));
    let worker = rig.worker(Arc::new(Runner::default()));
    let out = rig.out.join("r1.pdf");
    let id = worker.enqueue(rig.pdf_request(&out)).unwrap();
    gate.await_entered();
    let v = view(&worker, id);
    assert_eq!(v.state, "publishing", "{v:?}");
    assert!(v.cancellable, "{v:?}");
    worker.cancel(id);
    gate.release();
    let v = terminal(&worker, id);
    assert_eq!(v.outcome, Some(OutputOutcome::Cancelled), "{v:?}");
    assert_eq!(rig.out_listing(), Vec::<String>::new());
}

fn cancel_held_at(checkpoint: PublishCheckpoint, name: &str) {
    let rig = Rig::new(name);
    let gate = Arc::new(Gate::default());
    *rig.levers.hold_checkpoint.lock().unwrap() = Some((checkpoint, gate.clone()));
    let worker = rig.worker(Arc::new(Runner::default()));
    let out = rig.out.join("r1.pdf");
    let id = worker.enqueue(rig.pdf_request(&out)).unwrap();
    gate.await_entered();
    let v = view(&worker, id);
    assert!(!v.cancellable, "cancel is no longer offered: {v:?}");
    worker.cancel(id);
    gate.release();
    let v = terminal(&worker, id);
    assert!(
        matches!(&v.outcome, Some(OutputOutcome::Published { path, .. }) if path == &out),
        "{v:?}"
    );
    assert_valid_doc(&out, &layout_template(&rig.multi_up()).unwrap());
    assert_eq!(rig.out_listing(), ["r1.pdf"]);
}

/// The `BeforeRename` checkpoint runs after the last token check, so a cancel
/// that arrives there is too late. The job says so first: `cancellable` is
/// already false, and the outcome reports the published file.
#[test]
fn r1_a_cancel_held_at_the_before_rename_checkpoint_loses_and_says_so() {
    cancel_held_at(PublishCheckpoint::BeforeRename, "r1-before");
}

#[test]
fn r1_a_cancel_after_the_rename_reports_the_published_outcome() {
    cancel_held_at(PublishCheckpoint::Renamed, "r1-after");
}

// ---------------------------------------------------------------- review fixes

/// Each fault lands on the second append: the first job's outcome record.
fn a_failed_append_then_a_good_one_restores_every_intent(fault: JournalFault, name: &str) {
    let rig = Rig::new(name);
    *rig.levers.journal_faults.lock().unwrap() = [None, Some(fault)].into();
    let runner = Runner::answering(vec![unknown("first"), unknown("second")]);
    let worker = rig.worker(runner.clone());
    let first = worker.enqueue(rig.spool()).unwrap();
    terminal(&worker, first);
    let second = worker.enqueue(rig.spool()).unwrap();
    terminal(&worker, second);
    assert!(worker.journal_error().is_none());
    drop(worker);

    let reopened = rig.worker(runner.clone());
    assert!(
        reopened.journal_error().is_none(),
        "{:?}",
        reopened.journal_error()
    );
    assert_unknown(&reopened, first);
    assert_unknown(&reopened, second);
    assert_eq!(runner.calls(), 2);
}

#[test]
fn a_torn_journal_tail_is_cut_and_the_next_intent_lands_after_it() {
    let rig = Rig::new("torn-tail");
    let runner = Runner::answering(vec![unknown("first"), unknown("second")]);
    let (worker, first) = unknown_job(&rig, runner.clone());
    drop(worker);
    // A frame cut short: its length promises more than the file holds.
    let path = rig.journal.join(JOURNAL_FILE);
    let mut bytes = std::fs::read(&path).unwrap();
    let valid = bytes.len();
    bytes.extend_from_slice(&[200, 0, 0, 0, 1, 2, 3]);
    std::fs::write(&path, &bytes).unwrap();

    let worker = rig.worker(runner.clone());
    assert!(
        worker.journal_error().is_none(),
        "{:?}",
        worker.journal_error()
    );
    assert_unknown(&worker, first);
    let second = worker.enqueue(rig.spool()).unwrap();
    let v = terminal(&worker, second);
    assert_eq!(v.state, "unknown", "{v:?}");
    assert!(
        worker.journal_error().is_none(),
        "{:?}",
        worker.journal_error()
    );
    drop(worker);
    let after = std::fs::read(&path).unwrap();
    assert!(after.len() > valid);
    assert_eq!(&after[..valid], &bytes[..valid], "the valid records stand");

    let reopened = rig.worker(runner.clone());
    assert!(
        reopened.journal_error().is_none(),
        "{:?}",
        reopened.journal_error()
    );
    assert_unknown(&reopened, first);
    assert_unknown(&reopened, second);
    assert_eq!(journal_intents(&rig.journal).len(), 2);
    assert_eq!(runner.calls(), 2);
}

#[test]
fn a_short_journal_write_is_rolled_back_and_every_intent_survives() {
    a_failed_append_then_a_good_one_restores_every_intent(JournalFault::ShortWrite, "short");
}

#[test]
fn a_failed_journal_sync_is_rolled_back_and_every_intent_survives() {
    a_failed_append_then_a_good_one_restores_every_intent(JournalFault::SyncFails, "sync");
}

#[test]
fn a_failed_intent_append_stops_the_job_before_submit() {
    let rig = Rig::new("intent-fault");
    *rig.levers.journal_faults.lock().unwrap() = [Some(JournalFault::ShortWrite)].into();
    let runner = Runner::answering(vec![unknown("the good one")]);
    let worker = rig.worker(runner.clone());
    let stopped = worker.enqueue(rig.spool()).unwrap();
    let v = terminal(&worker, stopped);
    assert_eq!(failed_token(&v), "io", "{v:?}");
    assert_eq!(runner.calls(), 0);
    let good = worker.enqueue(rig.spool()).unwrap();
    terminal(&worker, good);
    assert_eq!(runner.calls(), 1);
    drop(worker);
    let reopened = rig.worker(runner);
    assert!(reopened.journal_error().is_none());
    assert_eq!(reopened.jobs().len(), 1);
    assert_unknown(&reopened, good);
}

#[test]
fn a_journal_that_cannot_be_repaired_refuses_spool_and_takes_no_more_appends() {
    let rig = Rig::new("broken");
    *rig.levers.journal_faults.lock().unwrap() = [Some(JournalFault::RepairFails)].into();
    let runner = Arc::new(Runner::default());
    let worker = rig.worker(runner.clone());
    let stopped = worker.enqueue(rig.spool()).unwrap();
    let v = terminal(&worker, stopped);
    assert_eq!(failed_token(&v), "io", "{v:?}");
    assert_eq!(runner.calls(), 0);
    let why = worker
        .journal_error()
        .expect("the journal is marked broken");
    assert!(why.contains("could not be repaired"), "{why}");
    assert!(worker.enqueue(rig.spool()).is_err());

    let path = rig.journal.join(JOURNAL_FILE);
    let before = std::fs::read(&path).unwrap();
    let out = rig.out.join("still.pdf");
    let id = worker.enqueue(rig.pdf_request(&out)).unwrap();
    assert_eq!(terminal(&worker, id).state, "succeeded");
    assert_eq!(std::fs::read(&path).unwrap(), before, "no further append");
}

/// An unknown job with its artifact on disk, and the worker that holds it.
fn unknown_job(rig: &Rig, runner: Arc<Runner>) -> (OutputWorker, OutputJobId) {
    let worker = rig.worker(runner);
    let id = worker.enqueue(rig.spool()).unwrap();
    terminal(&worker, id);
    assert_unknown(&worker, id);
    assert_eq!(rig.artifacts().len(), 1);
    (worker, id)
}

fn found(state: &str) -> SpoolLookup {
    SpoolLookup::Found {
        job_id: "office-9".into(),
        state: state.into(),
    }
}

#[test]
fn a_found_lookup_removes_the_artifact() {
    let rig = Rig::new("found-artifact");
    let runner = Runner::answering(vec![unknown("lost")]);
    let (worker, id) = unknown_job(&rig, runner.clone());
    runner.set_lookup(found("ipp-state:5"));
    worker.check_unknown(id).unwrap();
    assert!(rig.artifacts().is_empty(), "{:?}", rig.artifacts());
}

#[test]
fn a_found_lookup_keeps_the_artifact_while_a_retry_is_reading_it() {
    let rig = Rig::new("found-retrying");
    let runner = Runner::answering(vec![unknown("lost")]);
    let (worker, id) = unknown_job(&rig, runner.clone());
    let gate = Arc::new(Gate::default());
    *runner.hang.lock().unwrap() = Some(gate.clone());
    let retry = worker.retry_unknown(id, DuplicateRiskAccepted).unwrap();
    gate.await_entered();
    runner.set_lookup(found("ipp-state:5"));
    worker.check_unknown(id).unwrap();
    assert_eq!(rig.artifacts().len(), 1, "the retry's submit is running");
    gate.release();
    terminal(&worker, retry);
    wait_until("the artifact to go", || rig.artifacts().is_empty());
}

#[test]
fn a_retry_with_an_outcome_removes_the_artifact_and_an_unknown_retry_keeps_it() {
    for (name, answer) in [
        ("retry-acked", None),
        (
            "retry-refused",
            Some(SpoolAttempt::Refused {
                reason: "lp failed".into(),
            }),
        ),
    ] {
        let rig = Rig::new(name);
        let mut script = vec![unknown("lost")];
        script.extend(answer);
        let runner = Runner::answering(script);
        let (worker, id) = unknown_job(&rig, runner.clone());
        let retry = worker.retry_unknown(id, DuplicateRiskAccepted).unwrap();
        terminal(&worker, retry);
        wait_until("the artifact to go", || rig.artifacts().is_empty());
        assert_unknown(&worker, id);
    }

    let rig = Rig::new("retry-unknown");
    let runner = Runner::answering(vec![unknown("lost"), unknown("lost again")]);
    let (worker, id) = unknown_job(&rig, runner.clone());
    let retry = worker.retry_unknown(id, DuplicateRiskAccepted).unwrap();
    terminal(&worker, retry);
    assert_unknown(&worker, retry);
    assert_eq!(rig.artifacts().len(), 1, "the retry can still be retried");
    drop(worker);
    let reopened = rig.worker(runner);
    assert_eq!(rig.artifacts().len(), 1, "nor does a reopen remove it");
    assert_unknown(&reopened, retry);
}

#[test]
fn a_reopen_removes_the_artifact_of_a_retried_original_whose_retry_has_an_outcome() {
    let rig = Rig::new("reopen-retried");
    let runner = Runner::answering(vec![unknown("lost")]);
    let (worker, id) = unknown_job(&rig, runner.clone());
    let artifact = rig.artifacts().remove(0);
    let bytes = std::fs::read(&artifact).unwrap();
    let retry = worker.retry_unknown(id, DuplicateRiskAccepted).unwrap();
    terminal(&worker, retry);
    wait_until("the artifact to go", || rig.artifacts().is_empty());
    drop(worker);
    // As a crash before that removal would have left it.
    std::fs::write(&artifact, bytes).unwrap();
    let reopened = rig.worker(runner.clone());
    assert!(rig.artifacts().is_empty(), "{:?}", rig.artifacts());
    assert_unknown(&reopened, id);
    assert!(reopened.retry_unknown(id, DuplicateRiskAccepted).is_err());
    assert_eq!(runner.calls(), 2);
}

#[test]
fn a_lookup_that_finds_a_cancelled_or_aborted_job_fails_it_through_a_reopen() {
    for state in ["ipp-state:7", "ipp-state:8"] {
        let rig = Rig::new("spooler-ended");
        let runner = Runner::answering(vec![unknown("lost")]);
        let (worker, id) = unknown_job(&rig, runner.clone());
        runner.set_lookup(found(state));
        worker.check_unknown(id).unwrap();
        let check = |v: OutputJobView| {
            assert_eq!(v.state, "failed", "{v:?}");
            assert_eq!(failed_token(&v), "spool_failed", "{v:?}");
            let text = outcome_text(v.outcome.as_ref().unwrap());
            assert!(text.contains("cancelled or aborted"), "{text}");
        };
        check(view(&worker, id));
        assert!(rig.artifacts().is_empty(), "{:?}", rig.artifacts());
        drop(worker);
        let reopened = rig.worker(runner.clone());
        assert!(reopened.journal_error().is_none());
        check(view(&reopened, id));
        assert!(reopened.check_unknown(id).is_err());
        assert!(reopened.retry_unknown(id, DuplicateRiskAccepted).is_err());
        assert_eq!(runner.calls(), 1);
    }
}

#[test]
fn a_lookup_that_finds_any_other_state_stays_spooled_through_a_reopen() {
    for state in ["ipp-state:3", "ipp-state:5", "ipp-state:9", "status:0x0"] {
        let rig = Rig::new("spooler-other");
        let runner = Runner::answering(vec![unknown("lost")]);
        let (worker, id) = unknown_job(&rig, runner.clone());
        runner.set_lookup(found(state));
        worker.check_unknown(id).unwrap();
        let v = view(&worker, id);
        assert!(
            matches!(&v.outcome, Some(OutputOutcome::Spooled { job_id, .. }) if job_id == "office-9"),
            "{state}: {v:?}"
        );
        drop(worker);
        assert!(rig.worker(runner).jobs().is_empty(), "resolved: {state}");
    }
}

#[test]
fn a_retry_cancelled_while_queued_gives_the_original_its_retry_back() {
    let rig = Rig::new("retry-cancelled");
    let runner = Runner::answering(vec![unknown("lost")]);
    let (worker, id) = unknown_job(&rig, runner.clone());
    // A file job holds the worker, so the retry stays queued behind it.
    let gate = Arc::new(Gate::default());
    *rig.levers.hold.lock().unwrap() = Some(("rendering", gate.clone()));
    let blocker = worker
        .enqueue(rig.pdf_request(&rig.out.join("blocker.pdf")))
        .unwrap();
    gate.await_entered();
    let queued = worker.retry_unknown(id, DuplicateRiskAccepted).unwrap();
    assert_eq!(view(&worker, queued).state, "queued");
    assert!(worker.retry_unknown(id, DuplicateRiskAccepted).is_err());
    worker.cancel(queued);
    assert_eq!(
        view(&worker, queued).outcome,
        Some(OutputOutcome::Cancelled)
    );
    assert_eq!(
        rig.artifacts().len(),
        1,
        "the original can still be retried"
    );
    gate.release();
    terminal(&worker, blocker);

    let retry = worker.retry_unknown(id, DuplicateRiskAccepted).unwrap();
    let v = terminal(&worker, retry);
    assert!(
        matches!(v.outcome, Some(OutputOutcome::Spooled { .. })),
        "{v:?}"
    );
    assert_eq!(runner.calls(), 2, "the original, and exactly one retry");
    assert!(worker.retry_unknown(id, DuplicateRiskAccepted).is_err());
}

#[test]
fn a_retry_that_fails_its_hash_check_gives_the_original_its_retry_back() {
    let rig = Rig::new("retry-hash");
    let runner = Runner::answering(vec![unknown("lost")]);
    let (worker, id) = unknown_job(&rig, runner.clone());
    let artifact = rig.artifacts().remove(0);
    let bytes = std::fs::read(&artifact).unwrap();
    std::fs::write(&artifact, b"not what was validated").unwrap();
    let bad = worker.retry_unknown(id, DuplicateRiskAccepted).unwrap();
    let v = terminal(&worker, bad);
    assert_eq!(failed_token(&v), "validation_failed", "{v:?}");
    assert_eq!(runner.calls(), 1);

    std::fs::write(&artifact, bytes).unwrap();
    let retry = worker.retry_unknown(id, DuplicateRiskAccepted).unwrap();
    terminal(&worker, retry);
    assert_eq!(runner.calls(), 2);
}

// ---------------------------------------------------------------- the real queue

fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn json_object(fields: &[(&str, &str)]) -> String {
    let body: Vec<String> = fields
        .iter()
        .map(|(k, v)| format!("{}:{}", json_string(k), json_string(v)))
        .collect();
    format!("{{{}}}", body.join(","))
}

/// Seconds since the epoch as `YYYY-MM-DDTHH:MM:SSZ`.
fn utc_text(secs: u64) -> String {
    // Days to civil date, in the proleptic Gregorian calendar.
    let days = (secs / 86_400) as i64 + 719_468;
    let era = days.div_euclid(146_097);
    let doe = days.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let rest = secs % 86_400;
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest / 60 % 60,
        rest % 60
    )
}

fn env_or(names: &[&str], fallback: &str) -> String {
    names
        .iter()
        .find_map(|n| std::env::var(n).ok().filter(|v| !v.is_empty()))
        .unwrap_or_else(|| fallback.to_owned())
}

#[test]
fn the_receipt_helpers_write_valid_text() {
    assert_eq!(utc_text(0), "1970-01-01T00:00:00Z");
    assert_eq!(utc_text(1_709_210_096), "2024-02-29T12:34:56Z");
    assert_eq!(
        json_object(&[("a", "x\"y\\z"), ("b", "line\n")]),
        r#"{"a":"x\"y\\z","b":"line\n"}"#
    );
}

#[cfg(unix)]
fn production_worker(journal: &Path) -> OutputWorker {
    OutputWorker::production(journal, governor())
}

/// The band route, with `FOTELLA_REAL_OUTPUT` as `lpszOutput` when it is set.
#[cfg(windows)]
fn production_worker(journal: &Path) -> OutputWorker {
    OutputWorker::production_with_raster_output(
        journal,
        governor(),
        std::env::var("FOTELLA_REAL_OUTPUT").ok(),
    )
}

#[cfg(unix)]
fn real_lookup(queue: &str, nonce: &str) -> SpoolLookup {
    fotella_print::spool::unix::CupsRunner::default().lookup(queue, nonce, Duration::from_secs(15))
}

/// `EnumJobs`. An absent answer proves nothing here (contract section 11).
#[cfg(windows)]
fn real_lookup(queue: &str, nonce: &str) -> SpoolLookup {
    use fotella_app::output_worker::GdiLookupRunner;
    use fotella_print::spool::windows::SystemGdi;
    GdiLookupRunner(Arc::new(SystemGdi)).lookup(queue, nonce, Duration::from_secs(15))
}

/// One real job through the real worker. Unset, this prints `incomplete` and
/// passes, and that pass certifies nothing (contract section 11). It never
/// cancels or deletes anything in the queue; the caller owns the job, and its
/// temporary journal directory stays for the same reason.
#[test]
fn real_queue_receipt() {
    let queue = match std::env::var("FOTELLA_REAL_QUEUE") {
        Ok(queue) => queue,
        Err(std::env::VarError::NotPresent) => {
            println!("RECEIPT incomplete: FOTELLA_REAL_QUEUE not set");
            return;
        }
        Err(e) => panic!("FOTELLA_REAL_QUEUE: {e}"),
    };
    let dir = tempdir("real-queue");
    let journal = dir.join("library");
    let photo = quadrants(&dir, "receipt.png");
    let worker = production_worker(&journal);

    match worker.discover() {
        SpoolAvailability::Reachable { destinations, .. } if destinations.contains(&queue) => {}
        SpoolAvailability::Reachable { destinations, .. } => {
            panic!("discovery is reachable and does not list {queue}: {destinations:?}")
        }
        SpoolAvailability::NotReachable { state, reason } => {
            panic!("discovery is not reachable: state {state}: {reason}")
        }
    }

    let spec = template_spec(PrintTemplate::Single, PaperSize::Letter, 100, 1);
    let submitted = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let id = worker
        .enqueue(spool_request(spec, &[photo], &queue))
        .unwrap();
    // The band route's submit deadline is 30 minutes.
    let until = Instant::now() + Duration::from_secs(32 * 60);
    let v = loop {
        let v = view(&worker, id);
        if v.outcome.is_some() {
            break v;
        }
        assert!(Instant::now() < until, "no terminal state: {v:?}");
        std::thread::sleep(Duration::from_millis(50));
    };
    let outcome = v.outcome.expect("the loop waited for it");
    let (tag, job_id, nonce) = match &outcome {
        OutputOutcome::Spooled { job_id, nonce, .. } => {
            ("spooled", job_id.as_str(), nonce.as_str())
        }
        OutputOutcome::Unknown { nonce, .. } => ("unknown", "", nonce.as_str()),
        other => panic!(
            "the real queue did not take the job: {}",
            outcome_text(other)
        ),
    };
    let lookup = format!("{:?}", real_lookup(&queue, nonce));
    let receipt = json_object(&[
        (
            "host",
            &env_or(
                &["FOTELLA_RECEIPT_HOST", "HOSTNAME", "COMPUTERNAME"],
                "unknown",
            ),
        ),
        ("os", std::env::consts::OS),
        (
            "account",
            &env_or(&["USER", "USERNAME", "LOGNAME"], "unknown"),
        ),
        (
            "session_type",
            &env_or(&["FOTELLA_RECEIPT_SESSION"], "unknown"),
        ),
        ("queue", &queue),
        ("queue_kind", "virtual"),
        ("nonce", nonce),
        ("job_id", job_id),
        ("submitted_utc", &utc_text(submitted)),
        ("outcome", tag),
        ("lookup", &lookup),
        ("commit", &env_or(&["FOTELLA_RECEIPT_COMMIT"], "unknown")),
    ]);
    if let Some(path) = std::env::var_os("FOTELLA_RECEIPT_OUT") {
        std::fs::write(path, format!("{receipt}\n")).unwrap();
    }
    println!("RECEIPT {receipt}");
}
