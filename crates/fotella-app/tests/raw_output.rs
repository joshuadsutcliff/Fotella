//! Step 24 (WI-13): RAW photos in print and collage output.
//!
//! These tests drive the production output worker, the same path the print
//! modal uses. A RAW photo develops in the isolated `fotella-raw-worker`
//! through the app's `SourceLoader`, and the print crate never links
//! `rawler`.
//!
//! Inputs. The CR2 row uses the committed fixture
//! `tests/fixtures/raw/eos20d-raw.cr2`. The DNG row needs
//! `leica-q2-14bit.dng` anywhere under the directory named by
//! `FOTELLA_RAW_CORPUS`. The PDF oracle runs under `FOTELLA_ORACLE_PYTHON`
//! (pypdfium2 5.15.0).
//!
//! `FOTELLA_RAW_CORPUS` switches the corpus and oracle rows on. When it is
//! unset, those tests print a `RAW_OUTPUT ... NOT RUN` line and return, as
//! WI-13 rules for an absent corpus, so a plain workspace run stays green
//! and never reports them as run. When it is set, a missing oracle, worker
//! or file panics.
//!
//! The worker executable must exist beside the test binary or one directory
//! up, or at `FOTELLA_RAW_WORKER`. Build it first with
//! `cargo build -p fotella-image --features rawler --bin fotella-raw-worker`.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use fotella_app::output_worker::OutputWorker;
use fotella_app::raw::{worker_path, RawSources};
use fotella_core::MemoryGovernor;
use fotella_print::collage::CollageMode;
use fotella_print::layout::{PaperSize, PrintTemplate};
use fotella_ui::collage_view::collage_spec;
use fotella_ui::print_view::{
    template_spec, OutputContent, OutputJobView, OutputOutcome, OutputRequest, OutputSurface,
    OutputTarget,
};

const BUDGET: u64 = 2 << 30;
const WAIT: Duration = Duration::from_secs(10 * 60);
const DPI: u32 = 150;

/// The worker's decode counter and `FOTELLA_RAW_WORKER` are process-wide, so
/// the RAW tests run one at a time.
fn serial() -> MutexGuard<'static, ()> {
    static SERIAL: Mutex<()> = Mutex::new(());
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

fn worker_exe() -> PathBuf {
    let w = worker_path();
    assert!(
        w.is_file(),
        "no fotella-raw-worker at {}; build it with \
         `cargo build -p fotella-image --features rawler --bin fotella-raw-worker` \
         or set FOTELLA_RAW_WORKER",
        w.display()
    );
    w
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "fotella-raw-output-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Whether the corpus and oracle rows run. Prints the NOT RUN line when not.
fn corpus_rows(test: &str) -> bool {
    if std::env::var_os("FOTELLA_RAW_CORPUS").is_some() {
        return true;
    }
    println!("RAW_OUTPUT test={test} NOT RUN: FOTELLA_RAW_CORPUS is not set");
    false
}

fn cr2_fixture() -> PathBuf {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/raw/eos20d-raw.cr2");
    assert!(p.is_file(), "the CR2 fixture is missing: {}", p.display());
    p
}

fn files_under(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("cannot list {}: {e}", dir.display()))
    {
        let p = e.unwrap().path();
        if p.is_dir() {
            files_under(&p, out);
        } else {
            out.push(p);
        }
    }
}

/// `name` anywhere under `FOTELLA_RAW_CORPUS`. Panics when the variable is
/// unset or the file is absent.
fn corpus_file(name: &str) -> PathBuf {
    let root = std::env::var_os("FOTELLA_RAW_CORPUS")
        .map(PathBuf::from)
        .unwrap_or_else(|| panic!("FOTELLA_RAW_CORPUS is not set; it must name a corpus holding {name}"));
    assert!(root.is_dir(), "the RAW corpus {} is not a directory", root.display());
    let mut all = Vec::new();
    files_under(&root, &mut all);
    all.into_iter()
        .find(|p| p.file_name().is_some_and(|n| n == name))
        .unwrap_or_else(|| panic!("the RAW corpus {} has no {name}", root.display()))
}

/// Copy `src` into `dir`, so no sidecar from the source folder applies.
fn staged(dir: &Path, src: &Path) -> PathBuf {
    let dst = dir.join(src.file_name().unwrap());
    std::fs::copy(src, &dst).unwrap();
    dst
}

fn png(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    image::RgbImage::from_fn(600, 400, |x, y| {
        image::Rgb([(x * 255 / 600) as u8, (y * 255 / 400) as u8, 128])
    })
    .save_with_format(&path, image::ImageFormat::Png)
    .unwrap();
    path
}

fn terminal(worker: &OutputWorker, id: fotella_ui::print_view::OutputJobId) -> OutputJobView {
    let until = Instant::now() + WAIT;
    loop {
        if let Some(v) = worker.jobs().into_iter().find(|v| v.id == id) {
            if v.outcome.is_some() {
                return v;
            }
        }
        assert!(Instant::now() < until, "job {id:?} did not finish");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn pdf_request(sources: &[PathBuf], content: OutputContent, out: &Path) -> OutputRequest {
    OutputRequest {
        sources: sources.to_vec(),
        content,
        target: OutputTarget::PdfFile {
            path: out.to_path_buf(),
        },
    }
}

fn single(n: usize) -> OutputContent {
    OutputContent::Print(template_spec(PrintTemplate::Single, PaperSize::Letter, DPI, n))
}

/// Run one job on a fresh production worker and return its outcome.
fn run(dir: &Path, request: OutputRequest) -> OutputOutcome {
    let worker = OutputWorker::production(&dir.join("library"), MemoryGovernor::new(BUDGET).unwrap());
    assert!(worker.journal_error().is_none(), "{:?}", worker.journal_error());
    let id = worker.enqueue(request).unwrap();
    let v = terminal(&worker, id);
    v.outcome.expect("terminal job has an outcome")
}

fn published(outcome: &OutputOutcome) -> PathBuf {
    match outcome {
        OutputOutcome::Published { path, pages } => {
            assert_eq!(*pages, 1);
            path.clone()
        }
        other => panic!("the job did not publish: {other:?}"),
    }
}

/// Rasterise page 0 of `pdf` at 100 DPI through the oracle. Returns the RGB
/// bytes after the PPM header and the pixel size.
fn oracle(pdf: &Path, dir: &Path) -> (Vec<u8>, u32, u32) {
    let python = std::env::var("FOTELLA_ORACLE_PYTHON")
        .unwrap_or_else(|_| panic!("FOTELLA_ORACLE_PYTHON must name the oracle python (pypdfium2 5.15.0)"));
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../fotella-print/tests/oracle/raster.py");
    let ppm = dir.join("oracle.ppm");
    let out = std::process::Command::new(python)
        .arg(&script)
        .arg(pdf)
        .arg(&ppm)
        .args(["--dpi", "100", "--page", "0"])
        .output()
        .expect("the oracle python runs");
    assert!(
        out.status.success(),
        "oracle failed: {}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let json = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(json.contains("\"pypdfium2\": \"5.15.0\""), "{json}");
    eprintln!("oracle tool: {}", json.trim());
    let data = std::fs::read(&ppm).unwrap();
    // "P6\n<w> <h>\n255\n"
    let mut fields = Vec::new();
    let mut at = 0;
    while fields.len() < 4 {
        let start = at;
        while !data[at].is_ascii_whitespace() {
            at += 1;
        }
        fields.push(String::from_utf8_lossy(&data[start..at]).to_string());
        at += 1;
    }
    let w: u32 = fields[1].parse().unwrap();
    let h: u32 = fields[2].parse().unwrap();
    (data[at..].to_vec(), w, h)
}

/// The share of pixels that are not paper white, and the count of distinct
/// coarse colours among them. A developed photo is neither blank nor flat.
fn ink(rgb: &[u8]) -> (f64, usize) {
    let mut inked = 0usize;
    let mut colours = std::collections::HashSet::new();
    for p in rgb.as_chunks::<3>().0 {
        if p.iter().any(|&v| v < 245) {
            inked += 1;
            colours.insert((p[0] >> 4, p[1] >> 4, p[2] >> 4));
        }
    }
    (inked as f64 / (rgb.len() / 3) as f64, colours.len())
}

#[test]
fn print_pdf_with_raw_photo_embeds_developed_raster() {
    if !corpus_rows("print_pdf_with_raw_photo_embeds_developed_raster") {
        return;
    }
    let _serial = serial();
    worker_exe();
    for (row, input) in [
        ("cr2", cr2_fixture()),
        ("dng", corpus_file("leica-q2-14bit.dng")),
    ] {
        let dir = scratch(&format!("pdf-{row}"));
        let photo = staged(&dir, &input);
        let out = dir.join("print.pdf");
        // The per-photo cost the output plan charges the governor: the
        // decode's authorized bytes, then the frame kept while it develops.
        let probe = RawSources::new(worker_exe(), MemoryGovernor::new(BUDGET).unwrap())
            .output_probe(&photo)
            .unwrap_or_else(|e| panic!("{row}: probe failed: {e}"));
        println!(
            "RAW_COST row={row} developed_px={}x{} decode_bytes={} retained_bytes={}",
            probe.width, probe.height, probe.decode_bytes, probe.retained_bytes
        );
        let before = fotella_image::raw::last_decode_run();
        let outcome = run(&dir, pdf_request(&[photo], single(1), &out));
        let path = published(&outcome);
        let runs = fotella_image::raw::last_decode_run() - before;
        assert!(runs >= 1, "{row}: the RAW worker did not run");
        let (rgb, w, h) = oracle(&path, &dir);
        let (share, colours) = ink(&rgb);
        println!(
            "RAW_OUTPUT row={row} input={} worker_runs={runs} page_px={w}x{h} ink_share={share:.3} colours={colours}",
            input.display()
        );
        assert!(share > 0.25, "{row}: the page is mostly blank ({share:.3})");
        assert!(colours > 32, "{row}: the photo area is flat ({colours} colours)");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn collage_with_raw_photo_composes() {
    if !corpus_rows("collage_with_raw_photo_composes") {
        return;
    }
    let _serial = serial();
    worker_exe();
    let dir = scratch("collage");
    let sources = vec![staged(&dir, &cr2_fixture()), png(&dir, "beside.png")];
    let out = dir.join("collage.pdf");
    let content = OutputContent::Collage(collage_spec(
        CollageMode::Grid { rows: 1, cols: 2 },
        PaperSize::Letter,
        DPI,
        2,
    ));
    let before = fotella_image::raw::last_decode_run();
    let outcome = run(&dir, pdf_request(&sources, content, &out));
    let path = published(&outcome);
    let runs = fotella_image::raw::last_decode_run() - before;
    assert!(runs >= 1, "the RAW worker did not run for the collage");
    let (rgb, w, h) = oracle(&path, &dir);
    // The RAW is the left cell, the PNG the right. Each half carries ink.
    let half = |left: bool| {
        let mut px = Vec::new();
        for y in 0..h as usize {
            for x in 0..w as usize {
                if (x < w as usize / 2) == left {
                    let i = (y * w as usize + x) * 3;
                    px.extend_from_slice(&rgb[i..i + 3]);
                }
            }
        }
        ink(&px)
    };
    let (left, left_colours) = half(true);
    let (right, _) = half(false);
    println!(
        "RAW_OUTPUT row=collage worker_runs={runs} page_px={w}x{h} left_ink={left:.3} left_colours={left_colours} right_ink={right:.3}"
    );
    assert!(left > 0.1, "the RAW cell is blank ({left:.3})");
    assert!(left_colours > 32, "the RAW cell is flat ({left_colours} colours)");
    assert!(right > 0.1, "the PNG cell is blank ({right:.3})");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The raster route plans three times (before admission, then twice under
/// the permit). The RAW probe must run once, before admission, and the
/// develop once under the permit: two worker runs, never more.
#[test]
fn raster_file_with_raw_photo_probes_once_before_admission() {
    let _serial = serial();
    worker_exe();
    let dir = scratch("raster");
    let photo = staged(&dir, &cr2_fixture());
    let out = dir.join("print.png");
    let request = OutputRequest {
        sources: vec![photo],
        content: single(1),
        target: OutputTarget::RasterFile {
            path: out.clone(),
            format: fotella_export::ExportFormat::Png,
        },
    };
    let before = fotella_image::raw::last_decode_run();
    let outcome = run(&dir, request);
    let runs = fotella_image::raw::last_decode_run() - before;
    println!("RAW_OUTPUT row=raster worker_runs={runs} outcome={outcome:?}");
    let path = published(&outcome);
    assert!(path.is_file(), "no raster at {}", path.display());
    assert_eq!(runs, 2, "the worker ran {runs} times, not probe plus develop");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn raw_missing_worker_reports_per_photo_error() {
    let _serial = serial();
    let dir = scratch("missing-worker");
    let photo = staged(&dir, &cr2_fixture());
    let out = dir.join("print.pdf");
    let missing = dir.join("no-such-fotella-raw-worker");
    let previous = std::env::var_os("FOTELLA_RAW_WORKER");
    std::env::set_var("FOTELLA_RAW_WORKER", &missing);
    let outcome = run(&dir, pdf_request(std::slice::from_ref(&photo), single(1), &out));
    match previous {
        Some(v) => std::env::set_var("FOTELLA_RAW_WORKER", v),
        None => std::env::remove_var("FOTELLA_RAW_WORKER"),
    }
    println!("RAW_OUTPUT row=missing-worker outcome={outcome:?}");
    match &outcome {
        OutputOutcome::Failed { message, .. } => {
            let name = photo.file_name().unwrap().to_string_lossy();
            assert!(message.contains(name.as_ref()), "the error does not name the photo: {message}");
            assert!(
                message.contains("RAW worker is missing"),
                "the error does not give the reason: {message}"
            );
        }
        other => panic!("a missing worker did not fail the photo: {other:?}"),
    }
    assert!(!out.exists(), "a PDF was published without the photo");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn print_crate_does_not_link_rawler() {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = std::process::Command::new(cargo)
        .current_dir(&workspace)
        .args(["tree", "--offline", "-p", "fotella-print", "-e", "normal", "-i", "rawler"])
        .output()
        .expect("cargo tree runs");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    println!(
        "RAW_OUTPUT row=no-rawler exit={:?} stdout_bytes={} stderr={}",
        out.status.code(),
        stdout.len(),
        stderr.trim()
    );
    assert!(stdout.trim().is_empty(), "fotella-print links rawler:\n{stdout}");
    if !out.status.success() {
        assert!(
            stderr.contains("did not match any packages"),
            "cargo tree failed for another reason: {stderr}"
        );
    }
}
