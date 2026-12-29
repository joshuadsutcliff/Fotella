//! P6A-I2a gate: the PDF writer, the validator and the raster oracle.
//!
//! Oracle tests are `#[ignore]`, so a plain run lists them as ignored and
//! never as passed. With `--include-ignored` a missing `FOTELLA_ORACLE_PYTHON`
//! or a wrong tool version panics; no test returns early when the tool is
//! absent.

mod common;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use common::*;
use fotella_core::cancel::{AdmissionMode, AdmissionRequest};
use fotella_core::durable::{
    with_publish_faults, PublishCheckpoint, PublishFault, PublishHooks, WriteFault,
};
use fotella_core::output::OutputJobId;
use fotella_core::{CancelToken, MemoryGovernor};
use fotella_image::{BuiltinProfile, Profile};
use fotella_print::layout::*;
use fotella_print::*;

const MIB: u64 = 1 << 20;

fn job(n: u64) -> OutputJobId {
    OutputJobId(n)
}

fn doc_with(profile: OutputProfile, n: usize, per_page: u8) -> LayoutDocument {
    let mut doc = small_doc(
        100,
        PrintTemplate::MultiUp {
            rows: 1,
            cols: per_page,
        },
        n,
    );
    doc.profile = profile;
    doc
}

/// Files in `dir` that are not fixtures: the destination or a stage.
fn leftovers(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

struct Written {
    dir: TempDir,
    out: PathBuf,
    sources: OutputSources,
    doc: LayoutDocument,
}

/// A small two-page document: 4 sources, 2 per page, 100 DPI.
fn small_job(name: &str, profile: OutputProfile) -> Written {
    let dir = TempDir::new(name);
    let sources = sources_of(&fixture_files(&dir, 4, 400, 300));
    let out = dir.path("out");
    std::fs::create_dir_all(&out).unwrap();
    Written {
        dir,
        out,
        sources,
        doc: doc_with(profile, 4, 2),
    }
}

fn write(w: &Written, name: &str) -> Result<OutputReport, OutputError> {
    let governor = MemoryGovernor::new(64 * MIB).unwrap();
    write_pdf(
        &w.doc,
        &w.sources,
        &governor,
        &w.out.join(name),
        job(1),
        &CancelToken::new(),
    )
}

fn validate_bytes(w: &Written, bytes: &[u8], doc: &LayoutDocument) -> Result<(), OutputError> {
    let path = w.dir.path("copy.pdf");
    std::fs::write(&path, bytes).unwrap();
    let governor = MemoryGovernor::new(16 * MIB).unwrap();
    let permit = governor
        .admit(
            AdmissionRequest {
                peak_bytes: 8 * MIB,
                mode: AdmissionMode::Shared,
            },
            &CancelToken::new(),
        )
        .unwrap();
    let result = validate_pdf_file(&path, doc, &permit, &CancelToken::new());
    std::fs::remove_file(&path).unwrap();
    result
}

fn find(hay: &[u8], needle: &[u8]) -> usize {
    hay.windows(needle.len())
        .position(|w| w == needle)
        .unwrap_or_else(|| panic!("{:?} not found", String::from_utf8_lossy(needle)))
}

fn count(hay: &[u8], needle: &[u8]) -> usize {
    hay.windows(needle.len()).filter(|w| *w == needle).count()
}

// ------------------------------------------------------------- memory

fn sampled_rss_kb() -> u64 {
    let out = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .ok();
    out.and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0)
}

#[test]
fn pdf_memory_16_pages_300dpi_from_64_files_under_64mib() {
    let dir = TempDir::new("pdf16");
    let mut paths = Vec::new();
    for i in 0..64u32 {
        let path = dir.path(&format!("photo-{i:02}.png"));
        let (w, h) = match i {
            5 => (2000, 1500),
            i if i % 3 == 0 => (1000, 750),
            i if i % 3 == 1 => (1200, 900),
            _ => (1000, 1250),
        };
        write_fixture(&path, w, h, i);
        paths.push(path);
    }
    let sources = sources_of(&paths);
    let doc = small_doc_300(64);
    assert_eq!(doc.pages.len(), 16);
    let governor = MemoryGovernor::new(64 * MIB).unwrap();
    let dest = dir.path("sixteen.pdf");

    let stop = AtomicBool::new(false);
    let peak_rss = AtomicUsize::new(0);
    let started = Instant::now();
    let report = std::thread::scope(|scope| {
        scope.spawn(|| {
            while !stop.load(Ordering::SeqCst) {
                peak_rss.fetch_max(sampled_rss_kb() as usize, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(250));
            }
        });
        let r = write_pdf(
            &doc,
            &sources,
            &governor,
            &dest,
            job(16),
            &CancelToken::new(),
        );
        stop.store(true, Ordering::SeqCst);
        r
    })
    .unwrap();
    let size = std::fs::metadata(&dest).unwrap().len();
    eprintln!(
        "16-page PDF: {} bytes ({:.1} MiB) in {:?}; measured peak leased {} bytes ({:.2} MiB); sampled peak RSS {} KiB ({:.1} MiB)",
        size,
        size as f64 / MIB as f64,
        started.elapsed(),
        report.peak_leased_bytes,
        report.peak_leased_bytes as f64 / MIB as f64,
        peak_rss.load(Ordering::SeqCst),
        peak_rss.load(Ordering::SeqCst) as f64 / 1024.0,
    );
    assert_eq!(report.pages_written, 16);
    assert_eq!(report.bytes_written, size);
    assert!(report.peak_leased_bytes > 0);
    assert!(
        report.peak_leased_bytes <= 48 * MIB,
        "{} bytes leased",
        report.peak_leased_bytes
    );
    // Every page is 2550 x 3300 x 3 of image data, uncompressed.
    assert!(size > 16 * 2550 * 3300 * 3);
    assert!(governor.snapshot().is_settled());
    assert_eq!(
        leftovers(&dir.0)
            .iter()
            .filter(|n| n.starts_with(".fotella"))
            .count(),
        0
    );
}

fn small_doc_300(n: usize) -> LayoutDocument {
    small_doc(300, PrintTemplate::MultiUp { rows: 2, cols: 2 }, n)
}

// ------------------------------------------------------ the written file

#[test]
fn written_file_passes_the_validator_and_an_independent_parse() {
    let w = small_job("pdfparse", OutputProfile::Srgb);
    let report = write(&w, "a.pdf").unwrap();
    let bytes = std::fs::read(w.out.join("a.pdf")).unwrap();
    assert_eq!(report.bytes_written, bytes.len() as u64);
    assert_eq!(report.pages_written, 2);

    // The validator, over the file on disk.
    validate_bytes(&w, &bytes, &w.doc).unwrap();

    // An independent small parse, sharing nothing with validate.rs.
    assert!(bytes.starts_with(b"%PDF-1.7\n%"));
    assert!(bytes.ends_with(b"%%EOF\n"));
    assert_eq!(count(&bytes, b"/Type /Page /Parent"), 2);
    assert!(bytes[find(&bytes, b"/Count ") + 7] == b'2');
    // MediaBox of each page equals the layout.
    let boxes: Vec<usize> = bytes
        .windows(14)
        .enumerate()
        .filter(|(_, w)| *w == b"/MediaBox [0 0")
        .map(|(i, _)| i)
        .collect();
    assert_eq!(boxes.len(), 2);
    for at in boxes {
        let end = at + bytes[at..].iter().position(|b| *b == b']').unwrap();
        let text = std::str::from_utf8(&bytes[at + 14..end])
            .unwrap()
            .trim()
            .to_string();
        let mut it = text.split(' ').map(|t| t.parse::<f64>().unwrap());
        let (width, height) = (it.next().unwrap(), it.next().unwrap());
        assert!((width - 612.0).abs() < 0.01 && (height - 792.0).abs() < 0.01);
    }
    // One shared ICC stream, /N 3, holding exactly the built-in sRGB bytes.
    let icc = Profile::builtin(BuiltinProfile::Srgb).icc_bytes();
    assert_eq!(count(&bytes, b"/Alternate /DeviceRGB"), 1);
    assert_eq!(count(&bytes, icc), 1);
    assert_eq!(count(&bytes, b"/ColorSpace [/ICCBased 3 0 R]"), 2);
    let icc_obj = &bytes[find(&bytes, b"3 0 obj\n")..];
    assert!(icc_obj.starts_with(b"3 0 obj\n<< /N 3 /Alternate /DeviceRGB /Length "));
    // Every xref entry points at its "N 0 obj".
    let xref = find(&bytes, b"\nxref\n") + 1;
    let table = &bytes[xref + b"xref\n0 10\n".len()..];
    for n in 1..10usize {
        let entry = &table[n * 20..n * 20 + 20];
        let off: usize = std::str::from_utf8(&entry[..10]).unwrap().parse().unwrap();
        assert!(
            bytes[off..].starts_with(format!("{n} 0 obj\n").as_bytes()),
            "object {n}"
        );
    }
    let start = find(&bytes, b"startxref\n") + 10;
    let num: usize = std::str::from_utf8(
        &bytes[start..start + bytes[start..].iter().position(|b| *b == b'\n').unwrap()],
    )
    .unwrap()
    .parse()
    .unwrap();
    assert_eq!(num, xref);
}

// -------------------------------------------------- validator rejection

fn reject(w: &Written, bytes: &[u8], doc: &LayoutDocument, why: &str) {
    let err = validate_bytes(w, bytes, doc).expect_err(why);
    assert_eq!(err.token(), "validation_failed", "{why}: {err}");
    eprintln!("rejected ({why}): {err}");
}

fn good(name: &str) -> (Written, Vec<u8>) {
    let w = small_job(name, OutputProfile::Srgb);
    write(&w, "good.pdf").unwrap();
    let bytes = std::fs::read(w.out.join("good.pdf")).unwrap();
    validate_bytes(&w, &bytes, &w.doc).expect("the untouched copy passes");
    (w, bytes)
}

#[test]
fn validator_rejects_a_bad_header() {
    let (w, mut b) = good("vhead");
    b[7] = b'2';
    reject(&w, &b, &w.doc, "header version");
}

#[test]
fn validator_rejects_a_wrong_xref_offset() {
    let (w, mut b) = good("vxref");
    let xref = find(&b, b"\nxref\n") + 1;
    let entry = xref + b"xref\n0 10\n".len() + 20 * 3;
    b[entry + 9] = if b[entry + 9] == b'9' {
        b'8'
    } else {
        b[entry + 9] + 1
    };
    reject(&w, &b, &w.doc, "xref offset of object 3");
}

#[test]
fn validator_rejects_a_truncated_file() {
    let (w, b) = good("vtrunc");
    reject(&w, &b[..b.len() - 60], &w.doc, "tail cut");
    reject(&w, &b[..b.len() / 2], &w.doc, "half the file");
}

#[test]
fn validator_rejects_a_wrong_count() {
    let (w, mut b) = good("vcount");
    let at = find(&b, b"/Count 2") + 7;
    b[at] = b'3';
    reject(&w, &b, &w.doc, "/Count 3 for two pages");
    // A layout with a different page count also fails the untouched file.
    let (w, b) = good("vcount2");
    let mut doc = w.doc.clone();
    doc.pages.pop();
    reject(&w, &b, &doc, "layout has one page");
}

/// A document on a custom paper whose width prints with decimals, so a
/// MediaBox can be edited in place without moving any offset.
#[test]
fn validator_enforces_the_mediabox_tolerance() {
    let dir = TempDir::new("vbox");
    let sources = sources_of(&fixture_files(&dir, 2, 400, 300));
    let doc = layout_template(&TemplateSpec {
        paper: PaperSize::Custom {
            width_pt: 600.125,
            height_pt: 800.25,
        },
        orientation: Orientation::Portrait,
        margins: MarginPt {
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        },
        dpi: 100,
        spacing_pt: 0.0,
        background_rgba8: [255; 4],
        profile: OutputProfile::Srgb,
        template: PrintTemplate::Single,
        fit: FitMode::Contain,
        input_count: 2,
    })
    .unwrap();
    let w = Written {
        out: dir.path("out"),
        dir,
        sources,
        doc,
    };
    std::fs::create_dir_all(&w.out).unwrap();
    write(&w, "box.pdf").unwrap();
    let b = std::fs::read(w.out.join("box.pdf")).unwrap();
    validate_bytes(&w, &b, &w.doc).unwrap();
    let at = find(&b, b"[0 0 600.125 ") + 5;
    assert_eq!(&b[at..at + 7], b"600.125");
    // 0.02 pt off, same length: rejected by the MediaBox check itself.
    let mut off = b.clone();
    off[at..at + 7].copy_from_slice(b"600.145");
    let err = validate_bytes(&w, &off, &w.doc).unwrap_err();
    assert_eq!(err.token(), "validation_failed");
    assert!(err.to_string().contains("MediaBox"), "{err}");
    // 0.005 pt off: accepted.
    let mut close = b.clone();
    close[at..at + 7].copy_from_slice(b"600.130");
    validate_bytes(&w, &close, &w.doc).expect("0.005 pt is within the 0.01 pt tolerance");
    // A MediaBox the grammar does not allow: exponent and sign.
    for bad in [&b"6.001e2"[..], b"+600.12"] {
        let mut e = b.clone();
        e[at..at + 7].copy_from_slice(bad);
        reject(&w, &e, &w.doc, "MediaBox number outside the grammar");
    }
}

/// Finding 1: an xref entry of 21 bytes (an offset of eleven digits) is refused.
#[test]
fn finding1_validator_rejects_a_21_byte_xref_entry() {
    let (w, mut b) = good("vxref21");
    let xref = find(&b, b"\nxref\n") + 1;
    let entry = xref + b"xref\n0 10\n".len() + 20;
    b.insert(entry, b'1');
    reject(&w, &b, &w.doc, "xref entry of 21 bytes");
}

/// Finding 9: `/Length 2.805e6` equals 2,805,000 as a float and must still fail.
#[test]
fn finding9_validator_rejects_a_non_integer_length() {
    for replacement in [&b"2.805e6"[..], &b"+280500"[..], &b"2805.00"[..]] {
        let (w, mut b) = good("vlenfloat");
        let at = find(&b, b"/BitsPerComponent 8 /Length ") + 28;
        assert_eq!(&b[at..at + 7], b"2805000");
        b[at..at + 7].copy_from_slice(replacement);
        reject(&w, &b, &w.doc, "image /Length is not an integer");
    }
}

/// Finding 2: a public validator does not trust its document.
#[test]
fn finding2_validator_refuses_an_oversized_document_without_panicking() {
    let (w, b) = good("voversize");
    let mut doc = w.doc.clone();
    let page = doc.pages[0].clone();
    doc.pages.resize(MAX_PAGES_PER_JOB + 1, page.clone());
    let err = validate_bytes(&w, &b, &doc).unwrap_err();
    assert_eq!(err.token(), "layout_bounds", "{err}");
    let mut huge = w.doc.clone();
    huge.pages[0].width_pt = 1e7;
    assert_eq!(
        validate_bytes(&w, &b, &huge).unwrap_err().token(),
        "layout_bounds"
    );
    let mut none = w.doc.clone();
    none.pages.clear();
    assert_eq!(
        validate_bytes(&w, &b, &none).unwrap_err().token(),
        "layout_bounds"
    );
}

/// Finding 1: refuse before staging when an offset could need eleven digits.
#[test]
fn finding1_pdf_route_refuses_files_that_could_pass_ten_digit_offsets() {
    let doc_of = |pages: usize| {
        layout_template(&TemplateSpec {
            paper: PaperSize::A3,
            orientation: Orientation::Portrait,
            margins: MarginPt {
                top: 0.0,
                right: 0.0,
                bottom: 0.0,
                left: 0.0,
            },
            dpi: 600,
            spacing_pt: 0.0,
            background_rgba8: [255; 4],
            profile: OutputProfile::Srgb,
            template: PrintTemplate::Single,
            fit: FitMode::Contain,
            input_count: pages,
        })
        .unwrap()
    };
    // Real bounds: A3 at 600 DPI is 69.6 MP, 209 MB a page.
    check_document(&doc_of(48), MAX_SLOTS_PER_PAGE).unwrap();
    assert!(pdf_file_size_bound(&doc_of(47)) <= PDF_MAX_OFFSET);
    assert!(pdf_file_size_bound(&doc_of(48)) > PDF_MAX_OFFSET);
    let dir = TempDir::new("tendigit");
    let dest = dir.path("never.pdf");
    let governor = MemoryGovernor::new(64 * MIB).unwrap();
    let err = write_pdf(
        &doc_of(48),
        &OutputSources(Vec::new()),
        &governor,
        &dest,
        job(1),
        &CancelToken::new(),
    )
    .unwrap_err();
    assert_eq!(err.token(), "layout_bounds");
    assert!(err.to_string().contains("10-digit"), "{err}");
    assert!(!dest.exists());
    assert_eq!(governor.snapshot().leases_opened, 0);
}

#[test]
fn validator_rejects_missing_or_wrong_icc() {
    let (w, b) = good("vicc");
    let icc = Profile::builtin(BuiltinProfile::Srgb).icc_bytes();
    let at = find(&b, icc);
    let mut flipped = b.clone();
    flipped[at + icc.len() / 2] ^= 1;
    reject(&w, &flipped, &w.doc, "one ICC byte flipped");
    let mut renamed = b.clone();
    let at = find(&renamed, b"/ICCBased");
    renamed[at + 8] = b'x';
    reject(&w, &renamed, &w.doc, "image names no /ICCBased stream");
    let mut n4 = b.clone();
    let at = find(&n4, b"/N 3 ") + 3;
    n4[at] = b'4';
    reject(&w, &n4, &w.doc, "/N 4");
    // The other profile's bytes are the wrong ones for an sRGB layout.
    let mut p3 = w.doc.clone();
    p3.profile = OutputProfile::DisplayP3;
    reject(&w, &b, &p3, "expecting Display P3 bytes in an sRGB file");
}

#[test]
fn validator_rejects_a_wrong_length() {
    let (w, mut b) = good("vlen");
    let at = find(&b, b"/BitsPerComponent 8 /Length ") + 28;
    let end = at + b[at..].iter().position(|c| *c == b' ').unwrap();
    b[end - 1] = if b[end - 1] == b'9' {
        b'8'
    } else {
        b[end - 1] + 1
    };
    reject(&w, &b, &w.doc, "image /Length off by one");
}

// ----------------------------------------------------- publication

#[test]
fn destination_exists_leaves_the_sentinel_untouched_and_no_stage() {
    let w = small_job("pdfexists", OutputProfile::Srgb);
    let dest = w.out.join("taken.pdf");
    std::fs::write(&dest, b"DO_NOT_CLOBBER").unwrap();
    let err = write(&w, "taken.pdf").unwrap_err();
    assert_eq!(err.token(), "destination_exists");
    assert_eq!(std::fs::read(&dest).unwrap(), b"DO_NOT_CLOBBER");
    assert_eq!(leftovers(&w.out), ["taken.pdf"]);
}

fn hooks<'a>(
    at: impl FnMut(PublishCheckpoint, &Path) -> Option<PublishFault> + 'a,
) -> PublishHooks<'a> {
    PublishHooks {
        at: Box::new(at),
        ..PublishHooks::none()
    }
}

#[test]
fn a_validator_failure_through_the_publisher_hooks_leaves_nothing() {
    let w = small_job("pdfinject", OutputProfile::Srgb);
    let result = with_publish_faults(
        hooks(|cp, _| {
            (cp == PublishCheckpoint::Verified)
                .then_some(PublishFault::Io(std::io::ErrorKind::InvalidData))
        }),
        || write(&w, "never.pdf"),
    );
    let err = result.unwrap_err();
    assert_eq!(err.token(), "validation_failed", "{err}");
    assert!(leftovers(&w.out).is_empty(), "{:?}", leftovers(&w.out));
}

#[test]
fn cancel_at_each_state_ends_cancelled_with_nothing_and_after_the_rename_reports_published() {
    for (state, checkpoint) in [
        ("rendering", PublishCheckpoint::Created),
        ("flushing", PublishCheckpoint::Written),
        ("validating", PublishCheckpoint::Verified),
        ("before rename", PublishCheckpoint::Validated),
    ] {
        let w = small_job("pdfcancel", OutputProfile::Srgb);
        let cancel = CancelToken::new();
        let cancel_hook = cancel.clone();
        let governor = MemoryGovernor::new(64 * MIB).unwrap();
        let dest = w.out.join("c.pdf");
        let result = with_publish_faults(
            hooks(move |cp, _| {
                if cp == checkpoint {
                    cancel_hook.cancel();
                }
                None
            }),
            || write_pdf(&w.doc, &w.sources, &governor, &dest, job(2), &cancel),
        );
        let err = result.unwrap_err();
        assert_eq!(err.token(), "cancelled", "{state}: {err}");
        assert!(
            leftovers(&w.out).is_empty(),
            "{state}: {:?}",
            leftovers(&w.out)
        );
        assert!(governor.snapshot().is_settled(), "{state}");
    }
    // A cancel after the rename loses: the file is published and reported.
    let w = small_job("pdfcancel-after", OutputProfile::Srgb);
    let cancel = CancelToken::new();
    let cancel_hook = cancel.clone();
    let governor = MemoryGovernor::new(64 * MIB).unwrap();
    let dest = w.out.join("c.pdf");
    let report = with_publish_faults(
        hooks(move |cp, _| {
            if cp == PublishCheckpoint::Renamed {
                cancel_hook.cancel();
            }
            None
        }),
        || write_pdf(&w.doc, &w.sources, &governor, &dest, job(3), &cancel),
    )
    .unwrap();
    assert_eq!(report.path.as_deref(), Some(dest.as_path()));
    assert!(dest.exists());
    assert_eq!(leftovers(&w.out), ["c.pdf"]);
}

#[test]
fn source_replacement_between_bands_is_source_changed_with_no_output_and_no_stage() {
    let w = small_job("pdfreplace", OutputProfile::Srgb);
    let victim = w.sources.0[3].path.clone();
    let replaced = std::sync::Arc::new(AtomicBool::new(false));
    let replaced_hook = std::sync::Arc::clone(&replaced);
    let governor = MemoryGovernor::new(64 * MIB).unwrap();
    let dest = w.out.join("r.pdf");
    let result = with_publish_faults(
        PublishHooks {
            write: Box::new(move |len| {
                // Replace the file once about a megabyte (two bands) is out.
                let total = SO_FAR.fetch_add(len, Ordering::SeqCst) + len;
                if total > 1_000_000 && !replaced_hook.swap(true, Ordering::SeqCst) {
                    write_fixture(&victim, 420, 300, 99);
                }
                WriteFault::Pass
            }),
            ..PublishHooks::none()
        },
        || {
            write_pdf(
                &w.doc,
                &w.sources,
                &governor,
                &dest,
                job(4),
                &CancelToken::new(),
            )
        },
    );
    assert!(replaced.load(Ordering::SeqCst), "the hook ran");
    let err = result.unwrap_err();
    assert_eq!(err.token(), "source_changed", "{err}");
    assert!(leftovers(&w.out).is_empty(), "{:?}", leftovers(&w.out));
}

#[test]
fn same_size_same_mtime_edit_is_source_changed_with_no_output_and_no_stage() {
    let dir = TempDir::new("pdfinplace");
    let paths: Vec<_> = (0..4u32)
        .map(|i| {
            let p = dir.path(&format!("photo-{i}.png"));
            write_fixture_noted(&p, 400, 300, i, b"note\0aaaaaaaa");
            p
        })
        .collect();
    let sources = sources_of(&paths);
    let out = dir.path("out");
    std::fs::create_dir_all(&out).unwrap();
    let doc = doc_with(OutputProfile::Srgb, 4, 2);
    let edited = png_bytes_noted(
        400,
        300,
        &|x, y| fixture_pixel(400, 300, 2, x, y),
        Some(b"note\0bbbbbbbb"),
    );
    let done = std::sync::Arc::new(AtomicBool::new(false));
    let done_hook = std::sync::Arc::clone(&done);
    let target_path = paths[2].clone();
    let governor = MemoryGovernor::new(64 * MIB).unwrap();
    let dest = out.join("i.pdf");
    let result = with_publish_faults(
        PublishHooks {
            write: Box::new(move |_| {
                if !done_hook.swap(true, Ordering::SeqCst) {
                    rewrite_in_place_keeping_mtime(&target_path, &edited);
                }
                WriteFault::Pass
            }),
            ..PublishHooks::none()
        },
        || {
            write_pdf(
                &doc,
                &sources,
                &governor,
                &dest,
                job(5),
                &CancelToken::new(),
            )
        },
    );
    let err = result.unwrap_err();
    assert_eq!(err.token(), "source_changed", "{err}");
    assert!(leftovers(&out).is_empty(), "{:?}", leftovers(&out));
}

#[test]
fn both_profiles_embed_their_own_icc_bytes() {
    let srgb = Profile::builtin(BuiltinProfile::Srgb).icc_bytes();
    let p3 = Profile::builtin(BuiltinProfile::DisplayP3).icc_bytes();
    assert_ne!(srgb, p3);
    for (profile, own, other) in [
        (OutputProfile::Srgb, srgb, p3),
        (OutputProfile::DisplayP3, p3, srgb),
    ] {
        let w = small_job("pdfprofile", profile);
        write(&w, "p.pdf").unwrap();
        let bytes = std::fs::read(w.out.join("p.pdf")).unwrap();
        assert_eq!(
            count(&bytes, own),
            1,
            "{profile:?} embeds its own bytes once"
        );
        assert_eq!(
            count(&bytes, other),
            0,
            "{profile:?} embeds nothing of the other"
        );
        validate_bytes(&w, &bytes, &w.doc).unwrap();
    }
}

#[test]
fn repeat_output_is_byte_identical() {
    let w = small_job("pdfrepeat", OutputProfile::Srgb);
    write(&w, "one.pdf").unwrap();
    let governor = MemoryGovernor::new(64 * MIB).unwrap();
    write_pdf(
        &w.doc,
        &w.sources,
        &governor,
        &w.out.join("two.pdf"),
        job(77),
        &CancelToken::new(),
    )
    .unwrap();
    let a = std::fs::read(w.out.join("one.pdf")).unwrap();
    let b = std::fs::read(w.out.join("two.pdf")).unwrap();
    assert_eq!(a.len(), b.len());
    assert!(a == b, "two runs, two job ids, the same bytes");
}

#[test]
fn pdf_minimum_budget_refuses_below_and_completes_at() {
    let w = small_job("pdfmin", OutputProfile::Srgb);
    let plan = plan_document(&w.doc, &w.sources, 64 * MIB).unwrap();
    let minimum = plan.pdf_minimum_budget_bytes();
    let dest = w.out.join("m.pdf");
    let governor = MemoryGovernor::new(minimum - 1).unwrap();
    let err = write_pdf(
        &w.doc,
        &w.sources,
        &governor,
        &dest,
        job(6),
        &CancelToken::new(),
    )
    .unwrap_err();
    assert_eq!(err.token(), "memory_refused");
    assert!(leftovers(&w.out).is_empty());
    assert_eq!(governor.snapshot().leases_opened, 0);
    let governor = MemoryGovernor::new(minimum).unwrap();
    let report = write_pdf(
        &w.doc,
        &w.sources,
        &governor,
        &dest,
        job(6),
        &CancelToken::new(),
    )
    .unwrap();
    assert!(report.peak_leased_bytes <= minimum);
    eprintln!(
        "pdf minimum {minimum} bytes; measured peak {}",
        report.peak_leased_bytes
    );
}

// ----------------------------------------------------------- the oracle

static SO_FAR: AtomicUsize = AtomicUsize::new(0);

const TILE: usize = 32;
const W: usize = 850;
const H: usize = 1100;

#[derive(Clone)]
struct Rect {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    rgb: [u8; 3],
    patch: bool,
}

fn rect(x: usize, y: usize, w: usize, h: usize, rgb: [u8; 3], patch: bool) -> Rect {
    Rect {
        x,
        y,
        w,
        h,
        rgb,
        patch,
    }
}

fn hsv(h: f64, s: f64, v: f64) -> [u8; 3] {
    let i = (h * 6.0).floor();
    let f = h * 6.0 - i;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - f * s), v * (1.0 - (1.0 - f) * s));
    let (r, g, b) = match (i as i64) % 6 {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    [
        (r * 255.0).round() as u8,
        (g * 255.0).round() as u8,
        (b * 255.0).round() as u8,
    ]
}

/// The oracle fixture, in cells of the 850 x 1100 page: a frame, six flat
/// patches with hard edges, a grey ramp, a colour ramp and a bar pattern.
/// `layout_b` is the wrong photo; `red_delta` shifts the red of every patch.
fn spec(layout_b: bool, red_delta: i32) -> Vec<Rect> {
    let black = [0, 0, 0];
    let mut r = vec![rect(0, 0, W, H, [255, 255, 255], false)];
    let (x0, y0, x1, y1, t) = (50, 50, W - 50, H - 50, 2);
    r.push(rect(x0, y0, x1 - x0, t, black, false));
    r.push(rect(x0, y1 - t, x1 - x0, t, black, false));
    r.push(rect(x0, y0 + t, t, y1 - y0 - 2 * t, black, false));
    r.push(rect(x1 - t, y0 + t, t, y1 - y0 - 2 * t, black, false));
    let cols = [
        [255, 0, 0],
        [0, 160, 0],
        [0, 0, 255],
        [200, 170, 40],
        [180, 60, 160],
        [30, 150, 170],
    ];
    let a = [
        (90, 90, 140, 100),
        (300, 120, 100, 150),
        (480, 90, 170, 80),
        (120, 260, 90, 130),
        (560, 230, 120, 140),
        (330, 330, 150, 90),
    ];
    let b = [
        (560, 100, 120, 130),
        (100, 330, 160, 70),
        (330, 90, 90, 160),
        (450, 300, 140, 100),
        (100, 100, 150, 180),
        (650, 300, 100, 90),
    ];
    for ((x, y, w, h), c) in (if layout_b { b } else { a }).iter().zip(cols) {
        let mut c = c;
        c[0] = (i32::from(c[0]) + red_delta).clamp(0, 255) as u8;
        r.push(rect(*x, *y, *w, *h, c, true));
    }
    let (gx, gy, cx, cy, bx, by) = if layout_b {
        (220, 800, 130, 450, 400, 430)
    } else {
        (100, 450, 720, 650, 100, 600)
    };
    let bw = if layout_b { 280 } else { 400 };
    for i in 0..64usize {
        let g = (i as f64 * 255.0 / 63.0).round() as u8;
        r.push(rect(gx + 8 * i, gy, 8, 60, [g, g, g], false));
    }
    for i in 0..32usize {
        r.push(rect(
            cx,
            cy + 10 * i,
            60,
            10,
            hsv(i as f64 / 32.0, 0.9, 0.9),
            false,
        ));
    }
    for i in 0..bw / 8 {
        r.push(rect(bx + 8 * i, by, 4, 200, black, false));
    }
    r
}

fn paint(rects: &[Rect]) -> Vec<u8> {
    let mut px = vec![255u8; W * H * 3];
    for r in rects {
        for y in r.y..r.y + r.h {
            for x in r.x..r.x + r.w {
                px[(y * W + x) * 3..(y * W + x) * 3 + 3].copy_from_slice(&r.rgb);
            }
        }
    }
    px
}

/// The expected page moved down and right by `n` cells, white fill.
fn translate(px: &[u8], n: usize) -> Vec<u8> {
    let mut out = vec![255u8; W * H * 3];
    for y in n..H {
        for x in n..W {
            let (s, d) = (((y - n) * W + x - n) * 3, (y * W + x) * 3);
            out[d..d + 3].copy_from_slice(&px[s..s + 3]);
        }
    }
    out
}

#[derive(Debug)]
struct Metrics {
    best_shift: (i32, i32),
    max_tile_mad: f64,
    patch_max_delta: f64,
    frac_over_8: f64,
}

/// The four metrics of the spike's `compare.py`, ported.
fn metrics(expected: &[u8], actual: &[u8], rects: &[Rect]) -> Metrics {
    let mut over = 0usize;
    let (tx_n, ty_n) = (W.div_ceil(TILE), H.div_ceil(TILE));
    let mut tiles = vec![0u64; tx_n * ty_n];
    for y in 0..H {
        for x in 0..W {
            let at = (y * W + x) * 3;
            let mut big = false;
            for c in 0..3 {
                let d = expected[at + c].abs_diff(actual[at + c]);
                big |= d > 8;
                tiles[(y / TILE) * tx_n + x / TILE] += u64::from(d);
            }
            over += usize::from(big);
        }
    }
    let mut max_tile_mad = 0.0f64;
    for ty in 0..ty_n {
        for tx in 0..tx_n {
            let n = TILE.min(W - tx * TILE) * TILE.min(H - ty * TILE) * 3;
            max_tile_mad = max_tile_mad.max(tiles[ty * tx_n + tx] as f64 / n as f64);
        }
    }
    let mut patch_max_delta = 0.0f64;
    for r in rects.iter().filter(|r| r.patch) {
        let (x0, x1, y0, y1) = (r.x + 3, r.x + r.w - 3, r.y + 3, r.y + r.h - 3);
        let n = ((x1 - x0) * (y1 - y0)) as f64;
        let mut sums = [0f64; 3];
        for y in y0..y1 {
            for x in x0..x1 {
                for (c, s) in sums.iter_mut().enumerate() {
                    *s += f64::from(actual[(y * W + x) * 3 + c]);
                }
            }
        }
        for (c, sum) in sums.iter().enumerate() {
            patch_max_delta = patch_max_delta.max((sum / n - f64::from(r.rgb[c])).abs());
        }
    }
    // best_shift over a subsample of rows: every 6th plus rows at a
    // horizontal edge of the expected image.
    let row = |p: &[u8], y: usize| p[y * W * 3..(y + 1) * W * 3].to_vec();
    let mut ys: std::collections::BTreeSet<usize> = (3..H - 3).step_by(6).collect();
    for y in 4..H - 3 {
        if row(expected, y) != row(expected, y - 1) {
            ys.insert(y - 1);
            ys.insert(y);
        }
    }
    let m = 3usize;
    let mut best = (u64::MAX, 0usize, (0i32, 0i32));
    for dy in -3i32..=3 {
        for dx in -3i32..=3 {
            let mut sum = 0u64;
            for &y in ys.iter().filter(|y| (3..H - 3).contains(*y)) {
                let ay = (y as i32 + dy) as usize;
                let a = &expected[(y * W + m) * 3..(y * W + W - m) * 3];
                let b0 = ((ay * W) as i32 + m as i32 + dx) as usize * 3;
                let b = &actual[b0..b0 + a.len()];
                sum += a
                    .iter()
                    .zip(b)
                    .map(|(p, q)| u64::from(p.abs_diff(*q)))
                    .sum::<u64>();
            }
            let key = (sum, (dx.unsigned_abs() + dy.unsigned_abs()) as usize);
            if key < (best.0, best.1) {
                best = (sum, key.1, (dx, dy));
            }
        }
    }
    Metrics {
        best_shift: best.2,
        max_tile_mad,
        patch_max_delta,
        frac_over_8: over as f64 / (W * H) as f64,
    }
}

const MAX_TILE_MAD: f64 = 10.0;
const PATCH_MAX_DELTA: f64 = 4.0;
const FRAC_OVER_8: f64 = 0.03;

fn passes(m: &Metrics) -> bool {
    m.best_shift == (0, 0)
        && m.max_tile_mad <= MAX_TILE_MAD
        && m.patch_max_delta <= PATCH_MAX_DELTA
        && m.frac_over_8 <= FRAC_OVER_8
}

fn oracle_python() -> String {
    std::env::var("FOTELLA_ORACLE_PYTHON").unwrap_or_else(|_| {
        panic!("FOTELLA_ORACLE_PYTHON must name the oracle python (pypdfium2 5.15.0)")
    })
}

/// Rasterise page `page` of `pdf` at 100 DPI with the oracle; the script
/// itself refuses a wrong tool version, and this panics on its failure.
fn oracle_page(pdf: &Path, page: usize, scratch: &TempDir) -> Vec<u8> {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/oracle/raster.py");
    let ppm = scratch.path(&format!("oracle-{page}.ppm"));
    let out = std::process::Command::new(oracle_python())
        .arg(&script)
        .arg(pdf)
        .arg(&ppm)
        .args(["--dpi", "100", "--page", &page.to_string()])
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
    assert!(json.contains("\"pdfium\": \"159.0.8146.0"), "{json}");
    eprintln!("oracle tool: {}", json.trim());
    let data = std::fs::read(&ppm).unwrap();
    let header = format!("P6\n{W} {H}\n255\n");
    assert!(
        data.starts_with(header.as_bytes()),
        "oracle raster is not {W}x{H}"
    );
    data[header.len()..].to_vec()
}

fn page_doc() -> LayoutDocument {
    layout_template(&TemplateSpec {
        paper: PaperSize::Letter,
        orientation: Orientation::Portrait,
        margins: MarginPt {
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        },
        dpi: 100,
        spacing_pt: 0.0,
        background_rgba8: [255, 255, 255, 255],
        profile: OutputProfile::Srgb,
        template: PrintTemplate::Single,
        fit: FitMode::Contain,
        input_count: 1,
    })
    .unwrap()
}

/// Write each picture as a full-page source, make the PDF with the real
/// writer, and rasterise page `i` with the oracle.
fn oracle_pdf(dir: &TempDir, name: &str, pictures: &[Vec<u8>]) -> PathBuf {
    let mut paths = Vec::new();
    for (i, px) in pictures.iter().enumerate() {
        let p = dir.path(&format!("{name}-{i}.png"));
        std::fs::write(
            &p,
            png_bytes(W as u32, H as u32, &|x, y| {
                let at = (y as usize * W + x as usize) * 3;
                [px[at], px[at + 1], px[at + 2]]
            }),
        )
        .unwrap();
        paths.push(p);
    }
    let sources = sources_of(&paths);
    let mut doc = page_doc();
    if pictures.len() > 1 {
        let one = doc.pages[0].clone();
        doc.pages = (0..pictures.len())
            .map(|i| {
                let mut page = one.clone();
                page.page_index = i;
                page.slots[0].source_index = i;
                page
            })
            .collect();
    }
    let governor = MemoryGovernor::new(64 * MIB).unwrap();
    let out = dir.path(&format!("{name}.pdf"));
    write_pdf(&doc, &sources, &governor, &out, job(9), &CancelToken::new()).unwrap();
    out
}

fn report_line(label: &str, m: &Metrics) {
    eprintln!(
        "{label}: best_shift {:?} (limit (0,0)); max_tile_mad {:.4} (limit {MAX_TILE_MAD}, ratio {:.2}x); patch_max_delta {:.4} (limit {PATCH_MAX_DELTA}, ratio {:.2}x); frac_over_8 {:.6} (limit {FRAC_OVER_8}, ratio {:.2}x)",
        m.best_shift,
        m.max_tile_mad,
        m.max_tile_mad / MAX_TILE_MAD,
        m.patch_max_delta,
        m.patch_max_delta / PATCH_MAX_DELTA,
        m.frac_over_8,
        m.frac_over_8 / FRAC_OVER_8,
    );
}

#[test]
#[ignore = "needs FOTELLA_ORACLE_PYTHON"]
fn oracle_control_passes_and_the_three_negatives_fail_through_the_real_writer() {
    let dir = TempDir::new("oracle");
    let base_rects = spec(false, 0);
    let expected = paint(&base_rects);

    // Control: the base picture through the writer must pass every line.
    let control_pdf = oracle_pdf(&dir, "control", std::slice::from_ref(&expected));
    let control = metrics(&expected, &oracle_page(&control_pdf, 0, &dir), &base_rects);
    report_line("control", &control);
    assert!(passes(&control), "{control:?}");
    // The control must itself contain what the metrics are for.
    assert!(control.patch_max_delta < PATCH_MAX_DELTA);

    // Negative: a different photo.
    let wrong_photo = paint(&spec(true, 0));
    let pdf = oracle_pdf(&dir, "wrong-photo", &[wrong_photo]);
    let m = metrics(&expected, &oracle_page(&pdf, 0, &dir), &base_rects);
    report_line("wrong photo", &m);
    assert!(!passes(&m), "{m:?}");
    assert!(m.max_tile_mad > MAX_TILE_MAD || m.patch_max_delta > PATCH_MAX_DELTA);

    // Negative: a crop that is wrong by one cell.
    let wrong_crop = translate(&expected, 1);
    let pdf = oracle_pdf(&dir, "wrong-crop", &[wrong_crop]);
    let m = metrics(&expected, &oracle_page(&pdf, 0, &dir), &base_rects);
    report_line("wrong crop (1 cell)", &m);
    assert!(!passes(&m), "{m:?}");
    assert_ne!(m.best_shift, (0, 0));

    // Negative: red plus 12 on every patch.
    let wrong_colour = paint(&spec(false, 12));
    let pdf = oracle_pdf(&dir, "wrong-colour", &[wrong_colour]);
    let m = metrics(&expected, &oracle_page(&pdf, 0, &dir), &base_rects);
    report_line("wrong colour (red +12)", &m);
    assert!(!passes(&m), "{m:?}");
    assert!(m.patch_max_delta > PATCH_MAX_DELTA);
}

#[test]
#[ignore = "needs FOTELLA_ORACLE_PYTHON"]
fn oracle_every_page_of_a_multi_page_document_passes() {
    let dir = TempDir::new("oracle-multi");
    let (a, b) = (spec(false, 0), spec(true, 0));
    let pictures = [paint(&a), paint(&b)];
    let pdf = oracle_pdf(&dir, "multi", &pictures);
    for (page, (rects, px)) in [(a, &pictures[0]), (b, &pictures[1])]
        .into_iter()
        .enumerate()
    {
        let m = metrics(px, &oracle_page(&pdf, page, &dir), &rects);
        report_line(&format!("page {page}"), &m);
        assert!(passes(&m), "page {page}: {m:?}");
    }
}
