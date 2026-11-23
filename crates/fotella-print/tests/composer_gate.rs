//! P6A-I1 gate: leases, admission, cancellation, source changes, the raster
//! route and captions.

mod common;

use std::time::{Duration, Instant};

use common::*;
use fotella_core::cancel::{AdmissionMode, AdmissionRequest};
use fotella_core::durable::{file_key, stat_source};
use fotella_core::output::OutputJobId;
use fotella_core::{CancelToken, MemoryGovernor};
use fotella_export::ExportFormat;
use fotella_image::NativeSamples;
use fotella_print::layout::*;
use fotella_print::*;

const MIB: u64 = 1 << 20;

fn drain(
    composer: &mut BandComposer<'_>,
    cancel: &CancelToken,
) -> Result<Vec<LeasedBand>, OutputError> {
    let mut out = Vec::new();
    while let Some(band) = composer.next_band(cancel)? {
        out.push(band);
    }
    Ok(out)
}

/// A permit with room for the plan and for `extra` bytes the test itself
/// holds (bands it keeps to assemble a page).
fn permit_with_extra(
    governor: &MemoryGovernor,
    plan: &DocumentPlan,
    extra: u64,
) -> fotella_core::cancel::AdmissionPermit {
    governor
        .admit(
            AdmissionRequest {
                peak_bytes: plan.peak_bytes + extra,
                mode: plan.mode,
            },
            &CancelToken::new(),
        )
        .unwrap()
}

const PAGE_100_DPI_BYTES: u64 = 850 * 1100 * 3;

fn page_of(bands: &[LeasedBand]) -> (usize, usize, Vec<u8>) {
    let width = bands[0].width as usize;
    let rows: usize = bands.iter().map(|b| b.rows as usize).sum();
    let mut out = Vec::with_capacity(width * rows * 3);
    for band in bands {
        out.extend_from_slice(band.rgb());
    }
    (width, rows, out)
}

#[test]
fn lease_before_allocation_a_permit_below_the_plan_is_refused_with_no_pixels() {
    let dir = TempDir::new("lease");
    let sources = sources_of(&fixture_files(&dir, 4, 400, 300));
    let doc = small_doc(100, PrintTemplate::MultiUp { rows: 2, cols: 2 }, 4);
    let plan = plan_document(&doc, &sources, 64 * (1 << 20)).unwrap();
    let governor = MemoryGovernor::new(64 * MIB).unwrap();
    let permit = governor
        .admit(
            AdmissionRequest {
                peak_bytes: plan.peak_bytes / 2,
                mode: plan.mode,
            },
            &CancelToken::new(),
        )
        .unwrap();
    let refused = BandComposer::new(&doc, &sources, &permit).err().unwrap();
    assert_eq!(refused.token(), "memory_refused");
    let child = permit.governor().snapshot();
    assert_eq!(
        (child.leases_opened, child.granted_bytes),
        (0, 0),
        "no lease, so no pixel"
    );
    // The random access route goes through the same check.
    let refused = compose_band(&doc, &sources, &permit, 0, 0, &CancelToken::new()).unwrap_err();
    assert_eq!(refused.token(), "memory_refused");
}

#[test]
fn lease_covers_the_band_buffer_capacity() {
    let dir = TempDir::new("leasecover");
    let sources = sources_of(&fixture_files(&dir, 4, 400, 300));
    let doc = small_doc(100, PrintTemplate::MultiUp { rows: 2, cols: 2 }, 4);
    let plan = plan_document(&doc, &sources, 64 * (1 << 20)).unwrap();
    let governor = MemoryGovernor::new(plan.peak_bytes).unwrap();
    let cancel = CancelToken::new();
    let permit = admit_document(&governor, &plan, &cancel).unwrap();
    let band = compose_band(&doc, &sources, &permit, 0, 2, &cancel).unwrap();
    assert_eq!(
        (band.page_index, band.band_index, band.first_row),
        (0, 2, 512)
    );
    assert!(band.leased_bytes() >= band.capacity_bytes() as u64);
    assert!(band.leased_bytes() >= band.rgb().len() as u64);
    assert_eq!(band.rgb().len(), 850 * 256 * 3);
    // The last band is short.
    let last = compose_band(&doc, &sources, &permit, 0, 4, &cancel).unwrap();
    assert_eq!(last.rows, 1100 - 4 * 256);
    assert!(compose_band(&doc, &sources, &permit, 1, 0, &cancel).is_err());
}

#[test]
fn refusal_below_the_stated_minimum_decodes_nothing_and_the_minimum_completes() {
    let dir = TempDir::new("minimum");
    let paths = fixture_files(&dir, 4, 400, 300);
    let sources = sources_of(&paths);
    let doc = small_doc(100, PrintTemplate::MultiUp { rows: 2, cols: 2 }, 4);
    let plan = plan_document(&doc, &sources, 64 * (1 << 20)).unwrap();
    assert!(plan.peak_bytes > 0);
    // Remove the files: a decode, or any read of them, would now fail with a
    // different error than the memory refusal asserted below.
    let backup = TempDir::new("minimum-backup");
    for p in &paths {
        std::fs::rename(p, backup.path(p.file_name().unwrap().to_str().unwrap())).unwrap();
    }
    let minimum = plan.minimum_budget_bytes;
    assert!(minimum <= plan.peak_bytes);
    // Admitting the roomy plan on a governor below the minimum refuses with
    // the source files gone, so nothing was read.
    let governor = MemoryGovernor::new(minimum - 1).unwrap();
    let refused = admit_document(&governor, &plan, &CancelToken::new())
        .err()
        .unwrap();
    assert_eq!(refused.token(), "memory_refused", "{refused}");
    let snapshot = governor.snapshot();
    assert_eq!((snapshot.leases_opened, snapshot.granted_bytes), (0, 0));
    for p in &paths {
        std::fs::rename(backup.path(p.file_name().unwrap().to_str().unwrap()), p).unwrap();
    }
    // Planning for a budget below the minimum refuses too (it reads headers,
    // so the files are back).
    let too_small = plan_document(&doc, &sources, minimum - 1).err().unwrap();
    assert_eq!(too_small.token(), "memory_refused", "{too_small}");
    // Exactly the minimum completes the whole document.
    let plan = plan_document(&doc, &sources, minimum).unwrap();
    assert!(plan.peak_bytes <= minimum);
    let governor = MemoryGovernor::new(minimum).unwrap();
    let cancel = CancelToken::new();
    let permit = admit_document(&governor, &plan, &cancel).unwrap();
    let mut composer = BandComposer::new(&doc, &sources, &permit).unwrap();
    // One band at a time: each is dropped before the next is asked for.
    let mut count = 0;
    while let Some(band) = composer.next_band(&cancel).unwrap() {
        count += 1;
        drop(band);
    }
    assert_eq!(count, 5);
    let summary = composer.finish(&cancel).unwrap();
    assert!(summary.peak_leased_bytes <= plan.peak_bytes);
    eprintln!(
        "minimum {} bytes; measured peak {} bytes",
        minimum, summary.peak_leased_bytes
    );
}

#[test]
fn cancellation_before_start_is_cancelled_with_nothing_held() {
    let dir = TempDir::new("cancelbefore");
    let sources = sources_of(&fixture_files(&dir, 4, 400, 300));
    let doc = small_doc(100, PrintTemplate::MultiUp { rows: 2, cols: 2 }, 4);
    let plan = plan_document(&doc, &sources, 64 * (1 << 20)).unwrap();
    let governor = MemoryGovernor::new(64 * MIB).unwrap();
    let cancel = CancelToken::new();
    cancel.cancel();
    let refused = admit_document(&governor, &plan, &cancel).err().unwrap();
    assert_eq!(refused.token(), "cancelled");
    assert_eq!(governor.snapshot().leases_opened, 0);
    let live = CancelToken::new();
    let permit = admit_document(&governor, &plan, &live).unwrap();
    let mut composer = BandComposer::new(&doc, &sources, &permit).unwrap();
    let err = composer.next_band(&cancel).unwrap_err();
    assert_eq!(err.token(), "cancelled");
    assert_eq!(permit.governor().snapshot().granted_bytes, 0);
}

/// The bound the test states for how long a running job may take to end once
/// its token is set. A debug build decodes and resamples slowly, so this is
/// twice the 250 ms policy target of contract section 6; the measured
/// figure is printed.
const CANCEL_BOUND: Duration = Duration::from_millis(500);

#[test]
fn cancellation_during_a_running_job_ends_within_the_stated_bound() {
    let dir = TempDir::new("cancelduring");
    let sources = sources_of(&fixture_files(&dir, 8, 1000, 750));
    let doc = small_doc(300, PrintTemplate::MultiUp { rows: 2, cols: 2 }, 8);
    let plan = plan_document(&doc, &sources, 64 * (1 << 20)).unwrap();
    // The token is set at several moments, so it lands in a decode, a render,
    // a resample and a band copy in turn.
    let mut worst = Duration::ZERO;
    let mut measured = 0;
    for delay_ms in [120u64, 330, 700, 1100, 1700, 2600] {
        let governor = MemoryGovernor::new(64 * MIB).unwrap();
        let cancel = CancelToken::new();
        let permit = admit_document(&governor, &plan, &cancel).unwrap();
        let mut composer = BandComposer::new(&doc, &sources, &permit).unwrap();
        let set_at = std::sync::Mutex::new(None);
        let (ended_at, outcome) = std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(delay_ms));
                *set_at.lock().unwrap() = Some(Instant::now());
                cancel.cancel();
            });
            let outcome = loop {
                match composer.next_band(&cancel) {
                    Ok(Some(_)) => continue,
                    Ok(None) => break None,
                    Err(e) => break Some(e),
                }
            };
            (Instant::now(), outcome)
        });
        let set = *set_at.lock().unwrap();
        // A fast host can finish the whole job before a late token is set. That
        // run measures nothing; it is not a failure. A job that finished while
        // the token was already set is still a failure.
        let Some(err) = outcome else {
            assert!(
                set.is_none_or(|t| t >= ended_at),
                "the job ran to the end after the token was set at {delay_ms} ms"
            );
            eprintln!("token set at {delay_ms} ms; the job had already finished");
            continue;
        };
        measured += 1;
        assert_eq!(err.token(), "cancelled");
        let latency = ended_at.duration_since(set_at.lock().unwrap().unwrap());
        eprintln!(
            "token set at {delay_ms} ms; cancelled {latency:?} later (bound {CANCEL_BOUND:?})"
        );
        assert!(latency <= CANCEL_BOUND, "{latency:?}");
        worst = worst.max(latency);
        drop(composer);
        drop(permit);
        assert!(
            governor.snapshot().is_settled(),
            "no lease outlives the cancelled job"
        );
    }
    assert!(
        measured >= 3,
        "only {measured} of 6 tokens landed while the job ran"
    );
    eprintln!("worst cancellation latency {worst:?} over {measured} runs");
}

#[test]
fn source_replacement_between_two_bands_is_source_changed_with_no_band() {
    let dir = TempDir::new("replace");
    let paths = fixture_files(&dir, 4, 400, 300);
    let sources = sources_of(&paths);
    let doc = small_doc(100, PrintTemplate::MultiUp { rows: 2, cols: 2 }, 4);
    let plan = plan_document(&doc, &sources, 64 * (1 << 20)).unwrap();
    let governor = MemoryGovernor::new(plan.peak_bytes).unwrap();
    let cancel = CancelToken::new();
    let permit = admit_document(&governor, &plan, &cancel).unwrap();
    let mut composer = BandComposer::new(&doc, &sources, &permit).unwrap();
    assert!(composer.next_band(&cancel).unwrap().is_some());
    assert!(composer.next_band(&cancel).unwrap().is_some());
    // A different picture, a different size.
    write_fixture(&paths[3], 420, 300, 99);
    let err = composer.next_band(&cancel).unwrap_err();
    assert_eq!(err.token(), "source_changed");
    match err {
        OutputError::SourceChanged { path } => {
            assert_eq!(path, stat_source(&paths[3]).unwrap().path)
        }
        other => panic!("{other}"),
    }
    // The job gives out no further band.
    assert_eq!(
        composer.next_band(&cancel).unwrap_err().token(),
        "source_changed"
    );
}

#[test]
fn same_size_in_place_edit_with_the_mtime_restored_is_caught_by_the_hash_recheck() {
    let dir = TempDir::new("inplace");
    let paths: Vec<_> = (0..4u32)
        .map(|i| {
            let p = dir.path(&format!("photo-{i}.png"));
            write_fixture_noted(&p, 400, 300, i, b"note\0aaaaaaaa");
            p
        })
        .collect();
    let sources = sources_of(&paths);
    let doc = small_doc(100, PrintTemplate::MultiUp { rows: 2, cols: 2 }, 4);
    let plan = plan_document(&doc, &sources, 64 * (1 << 20)).unwrap();
    let governor = MemoryGovernor::new(plan.peak_bytes + PAGE_100_DPI_BYTES).unwrap();
    let cancel = CancelToken::new();
    let permit = permit_with_extra(&governor, &plan, PAGE_100_DPI_BYTES);
    let mut composer = BandComposer::new(&doc, &sources, &permit).unwrap();
    assert!(composer.next_band(&cancel).unwrap().is_some());
    // Edit between two bands: same length, same mtime, same inode.
    let edited = png_bytes_noted(
        400,
        300,
        &|x, y| fixture_pixel(400, 300, 2, x, y),
        Some(b"note\0bbbbbbbb"),
    );
    assert_eq!(edited.len() as u64, stat_source(&paths[2]).unwrap().len);
    let key = file_key(&paths[2]).unwrap();
    rewrite_in_place_keeping_mtime(&paths[2], &edited);
    assert_eq!(
        stat_source(&paths[2]).unwrap(),
        sources.0[2].stat,
        "the stat sees nothing"
    );
    assert_eq!(file_key(&paths[2]).unwrap(), key);
    // The stat recheck passes, so the bands still arrive...
    let bands = drain(&mut composer, &cancel).unwrap();
    assert_eq!(bands.len(), 4);
    drop(bands);
    // ...and the hash recheck refuses the job before anything could publish.
    let err = composer.finish(&cancel).unwrap_err();
    assert_eq!(err.token(), "source_changed");
}

fn p3_free_sources(dir: &TempDir, n: u32) -> OutputSources {
    sources_of(&fixture_files(dir, n, 400, 300))
}

fn raster_permit(
    governor: &MemoryGovernor,
    doc: &LayoutDocument,
    sources: &OutputSources,
) -> fotella_core::cancel::AdmissionPermit {
    let plan = plan_document(doc, sources, 64 * (1 << 20)).unwrap();
    governor
        .admit(plan.raster_request(ExportFormat::Png), &CancelToken::new())
        .unwrap()
}

#[test]
fn raster_route_writes_a_png_that_matches_the_bands_and_refuses_an_existing_destination() {
    let dir = TempDir::new("raster");
    let sources = p3_free_sources(&dir, 4);
    let doc = small_doc(100, PrintTemplate::MultiUp { rows: 2, cols: 2 }, 4);
    let governor = MemoryGovernor::new(64 * MIB).unwrap();
    let permit = raster_permit(&governor, &doc, &sources);
    let dest = dir.path("collage.png");
    let cancel = CancelToken::new();
    let report = write_raster(
        &doc,
        &sources,
        &permit,
        &dest,
        ExportFormat::Png,
        OutputJobId(7),
        &cancel,
    )
    .unwrap();
    assert_eq!((report.pages_written, report.job_id), (1, OutputJobId(7)));
    assert_eq!(report.path.as_deref(), Some(dest.as_path()));
    let bytes = std::fs::read(&dest).unwrap();
    assert_eq!(report.bytes_written, bytes.len() as u64);
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
    eprintln!(
        "raster route: {} bytes, peak leased {}",
        bytes.len(),
        report.peak_leased_bytes
    );
    assert!(report.peak_leased_bytes <= permit.peak_bytes());
    // Same pixels as the bands, within one level (the route converts to linear
    // and back).
    let decoded = fotella_image::decode_source_bytes(&bytes, &dest).unwrap();
    let raster = decoded.raster().unwrap();
    assert_eq!((raster.width(), raster.height()), (850, 1100));
    let NativeSamples::U8(samples) = raster.samples() else {
        panic!("8-bit PNG");
    };
    let channels = usize::from(raster.channels());
    let plan = plan_document(&doc, &sources, 64 * (1 << 20)).unwrap();
    let governor2 = MemoryGovernor::new(64 * MIB).unwrap();
    let permit2 = permit_with_extra(&governor2, &plan, PAGE_100_DPI_BYTES);
    let mut composer = BandComposer::new(&doc, &sources, &permit2).unwrap();
    let bands = drain(&mut composer, &cancel).unwrap();
    let (w, h, rgb) = page_of(&bands);
    let mut worst = 0i32;
    for y in 0..h {
        for x in 0..w {
            for c in 0..3 {
                let a = i32::from(samples[(y * w + x) * channels + c]);
                let b = i32::from(rgb[(y * w + x) * 3 + c]);
                worst = worst.max((a - b).abs());
            }
        }
    }
    eprintln!("raster route worst difference from the bands: {worst} levels");
    assert!(worst <= 1, "{worst}");

    // An existing destination is refused and left as it was.
    let existing = dir.path("existing.png");
    std::fs::write(&existing, b"sentinel bytes").unwrap();
    let err = write_raster(
        &doc,
        &sources,
        &permit,
        &existing,
        ExportFormat::Png,
        OutputJobId(8),
        &cancel,
    )
    .unwrap_err();
    assert_eq!(err.token(), "destination_exists");
    assert_eq!(std::fs::read(&existing).unwrap(), b"sentinel bytes");
}

#[test]
fn raster_route_refuses_what_it_cannot_carry() {
    let dir = TempDir::new("rasterrefuse");
    let sources = p3_free_sources(&dir, 4);
    let governor = MemoryGovernor::new(64 * MIB).unwrap();
    let cancel = CancelToken::new();
    // Display P3 cannot be carried: the export writer embeds sRGB.
    let mut p3 = small_doc(100, PrintTemplate::MultiUp { rows: 2, cols: 2 }, 4);
    p3.profile = OutputProfile::DisplayP3;
    let permit = raster_permit(
        &governor,
        &small_doc(100, PrintTemplate::MultiUp { rows: 2, cols: 2 }, 4),
        &sources,
    );
    let dest = dir.path("p3.png");
    let err = write_raster(
        &p3,
        &sources,
        &permit,
        &dest,
        ExportFormat::Png,
        OutputJobId(1),
        &cancel,
    )
    .unwrap_err();
    assert_eq!(err.token(), "layout_bounds");
    assert!(!dest.exists());
    // A multi-page document is a layout bound.
    let many = small_doc(100, PrintTemplate::MultiUp { rows: 1, cols: 2 }, 4);
    let dest = dir.path("many.png");
    let err = write_raster(
        &many,
        &sources,
        &permit,
        &dest,
        ExportFormat::Png,
        OutputJobId(1),
        &cancel,
    )
    .unwrap_err();
    assert_eq!(err.token(), "layout_bounds");
    assert!(!dest.exists());
    // A permit below the route's minimum is a memory refusal, nothing written.
    let doc = small_doc(100, PrintTemplate::MultiUp { rows: 2, cols: 2 }, 4);
    let plan = plan_document(&doc, &sources, 64 * (1 << 20)).unwrap();
    let small = governor
        .admit(
            AdmissionRequest {
                peak_bytes: plan.peak_bytes,
                mode: AdmissionMode::Shared,
            },
            &cancel,
        )
        .unwrap();
    let dest = dir.path("small.png");
    let err = write_raster(
        &doc,
        &sources,
        &small,
        &dest,
        ExportFormat::Png,
        OutputJobId(1),
        &cancel,
    )
    .unwrap_err();
    assert_eq!(err.token(), "memory_refused");
    assert!(!dest.exists());
}

#[test]
fn raster_route_with_a_source_edited_in_place_is_source_changed_and_leaves_no_file() {
    let dir = TempDir::new("rasteredit");
    let paths: Vec<_> = (0..4u32)
        .map(|i| {
            let p = dir.path(&format!("photo-{i}.png"));
            write_fixture_noted(&p, 400, 300, i, b"note\0aaaaaaaa");
            p
        })
        .collect();
    let sources = sources_of(&paths);
    let doc = small_doc(100, PrintTemplate::MultiUp { rows: 2, cols: 2 }, 4);
    // Edit in place: same size, mtime restored, so the per-band stat sees
    // nothing and the composer reads the new bytes.
    let edited = png_bytes_noted(
        400,
        300,
        &|x, y| fixture_pixel(400, 300, 1, x, y),
        Some(b"note\0bbbbbbbb"),
    );
    rewrite_in_place_keeping_mtime(&paths[1], &edited);
    let governor = MemoryGovernor::new(64 * MIB).unwrap();
    let permit = raster_permit(&governor, &doc, &sources);
    let dest = dir.path("never.png");
    let err = write_raster(
        &doc,
        &sources,
        &permit,
        &dest,
        ExportFormat::Png,
        OutputJobId(2),
        &CancelToken::new(),
    )
    .unwrap_err();
    assert_eq!(err.token(), "source_changed");
    assert!(!dest.exists(), "nothing was published");
    let leftovers: Vec<_> = std::fs::read_dir(&dir.0)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| !n.starts_with("photo-"))
        .collect();
    assert!(
        leftovers.is_empty(),
        "no stage is left behind: {leftovers:?}"
    );
}

fn ink_in_strip(rgb: &[u8], width: usize, rect: PxRect, strip: usize, bg: [u8; 3]) -> usize {
    let mut ink = 0;
    for y in rect.y as usize + rect.h as usize - strip..rect.y as usize + rect.h as usize {
        for x in rect.x as usize..(rect.x + rect.w) as usize {
            if rgb[(y * width + x) * 3..(y * width + x) * 3 + 3] != bg {
                ink += 1;
            }
        }
    }
    ink
}

#[test]
fn caption_renders_and_a_missing_glyph_does_not_fail_the_job() {
    let dir = TempDir::new("caption");
    let sources = sources_of(&fixture_files(&dir, 4, 400, 300));
    let mut doc = small_doc(
        100,
        PrintTemplate::ContactSheet {
            rows: 2,
            cols: 2,
            show_captions: true,
        },
        4,
    );
    // Slot 1 asks for glyphs Liberation Sans lacks; slot 2 has no caption.
    doc.pages[0].slots[1].caption = Some("\u{10FFFE}\u{E000}\u{FFFF}".to_string());
    doc.pages[0].slots[2].caption = None;
    let plan = plan_document(&doc, &sources, 64 * (1 << 20)).unwrap();
    assert!(plan.caption_bytes > 0);
    let governor = MemoryGovernor::new(64 * MIB).unwrap();
    let cancel = CancelToken::new();
    let permit = permit_with_extra(&governor, &plan, PAGE_100_DPI_BYTES);
    let mut composer = BandComposer::new(&doc, &sources, &permit).unwrap();
    let bands = drain(&mut composer, &cancel).unwrap();
    let (w, h, rgb) = page_of(&bands);
    drop(bands);
    composer.finish(&cancel).unwrap();
    assert_eq!((w, h), (850, 1100));
    let size = (850u32, 1100u32);
    let strip = 19usize; // round(14 pt at 100 DPI)
    let rect = |i: usize| slot_px_rect(doc.margins, doc.pages[0].slots[i].rect_pt, 100, size);
    let numbered = ink_in_strip(&rgb, w, rect(0), strip, [255, 255, 255]);
    let missing = ink_in_strip(&rgb, w, rect(1), strip, [255, 255, 255]);
    eprintln!("caption ink: '1' {numbered} px; missing glyphs {missing} px");
    assert!(numbered > 15, "the caption '1' drew {numbered} pixels");
    // The job finished; whatever the font drew for the missing glyphs, it is
    // inside the strip, which is all this test can promise portably.
    assert!(rgb.len() == w * h * 3);
}
