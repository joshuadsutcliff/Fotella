//! Fixes from the independent review of P6A-I2a. Each test names the finding.

mod common;

use common::*;
use fotella_core::{CancelToken, MemoryGovernor};
use fotella_edit::sidecar::record_sidecar_bytes;
use fotella_edit::{FloatStack, Op, Rotate, StackRecord};
use fotella_export::ExportFormat;
use fotella_print::collage::{layout_collage, CollageMode, CollageSpec};
use fotella_print::layout::*;
use fotella_print::*;

const MIB: u64 = 1 << 20;

fn single_page(paper: PaperSize, dpi: u32) -> LayoutDocument {
    layout_template(&TemplateSpec {
        paper,
        orientation: Orientation::Portrait,
        margins: MarginPt {
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0,
        },
        dpi,
        spacing_pt: 0.0,
        background_rgba8: [255, 255, 255, 255],
        profile: OutputProfile::Srgb,
        template: PrintTemplate::Single,
        fit: FitMode::Contain,
        input_count: 1,
    })
    .unwrap()
}

/// Run `doc` to the end at exactly its minimum budget.
fn complete_at_minimum(doc: &LayoutDocument, sources: &OutputSources) -> DocumentPlan {
    let big = plan_document(doc, sources, 1 << 30).unwrap();
    let minimum = big.minimum_budget_bytes;
    let plan = plan_document(doc, sources, minimum).unwrap();
    assert!(plan.peak_bytes <= minimum);
    let governor = MemoryGovernor::new(minimum).unwrap();
    let cancel = CancelToken::new();
    let permit = admit_document(&governor, &plan, &cancel).unwrap();
    let mut composer = BandComposer::with_plan(doc, sources, &permit, &plan).unwrap();
    let mut bands = 0;
    while let Some(b) = composer.next_band(&cancel).unwrap() {
        bands += 1;
        drop(b);
    }
    assert!(bands > 0);
    let summary = composer.finish(&cancel).unwrap();
    assert!(summary.peak_leased_bytes <= minimum);
    eprintln!(
        "minimum {minimum}: peak leased {}, mode {:?}",
        summary.peak_leased_bytes, plan.mode
    );
    plan
}

/// Finding 3: an orientation-6 JPEG is stored 2400 x 1800 and decoded
/// 1800 x 2400. The plan must cover both, and the job must complete at the
/// minimum with the mode the render needs.
#[test]
fn finding3_orientation_6_jpeg_completes_at_the_minimum_with_the_right_mode() {
    let dir = TempDir::new("exif6");
    let (w, h) = (2400u32, 1800u32);
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let p = fixture_pixel(w, h, 1, x, y);
            rgba.extend_from_slice(&[p[0], p[1], p[2], 255]);
        }
    }
    let plain = dir.path("plain.jpg");
    fotella_export::export_rgba(w, h, &rgba, ExportFormat::Jpeg, &plain).unwrap();
    let mut bytes = std::fs::read(&plain).unwrap();
    assert_eq!(&bytes[..2], &[0xFF, 0xD8]);
    // APP1 "Exif" with one IFD0 entry: Orientation (0x0112), SHORT, value 6.
    let mut app1 = vec![0xFF, 0xE1, 0x00, 0x22];
    app1.extend_from_slice(b"Exif\0\0");
    app1.extend_from_slice(b"MM\0\x2A\0\0\0\x08");
    app1.extend_from_slice(&[0, 1, 0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0, 0, 0, 0, 0]);
    assert_eq!(app1.len(), 2 + 0x22);
    bytes.splice(2..2, app1);
    let path = dir.path("exif6.jpg");
    std::fs::write(&path, &bytes).unwrap();

    // The decoder really turns it: stored 2400 x 1800, shown 1800 x 2400.
    let decoded = fotella_image::decode_source_bytes(&bytes, &path).unwrap();
    let raster = decoded.raster().unwrap();
    assert_eq!((raster.width(), raster.height()), (1800, 2400));

    let sources = sources_of(&[path]);
    let doc = single_page(PaperSize::Letter, 100);
    let plan = complete_at_minimum(&doc, &sources);
    assert!(plan.sources[0].tiled);
    assert_eq!(plan.mode, fotella_core::cancel::AdmissionMode::Exclusive);
}

/// Finding 3: a Rotate record turns a landscape source portrait.
#[test]
fn finding3_rotate_record_completes_at_the_minimum() {
    let dir = TempDir::new("rotrec");
    let path = dir.path("wide.png");
    write_fixture(&path, 1000, 750, 2);
    let mut sources = sources_of(std::slice::from_ref(&path));
    let record = StackRecord::V2(FloatStack::from_ops(vec![Op::Rotate(Rotate::Cw90)]).unwrap());
    sources.0[0].edit_record = record_sidecar_bytes("wide.png", &record);
    let doc = single_page(PaperSize::Letter, 100);
    let plan = complete_at_minimum(&doc, &sources);
    eprintln!(
        "rotate plan mode {:?}, tiled {}",
        plan.mode, plan.sources[0].tiled
    );
}

/// Finding 4: horizontal taps (200 per column) share the vertical tap vector
/// (about 100 per row); the vector must be sized for the larger.
#[test]
fn finding4_20000_by_100_source_in_a_100_by_100_slot_does_not_outgrow_its_lease() {
    let dir = TempDir::new("wide20000");
    let path = dir.path("strip.png");
    write_fixture(&path, 20000, 100, 3);
    let sources = sources_of(&[path]);
    let doc = single_page(
        PaperSize::Custom {
            width_pt: 72.0,
            height_pt: 72.0,
        },
        100,
    );
    assert_eq!(page_px(72.0, 72.0, 100), (100, 100));
    complete_at_minimum(&doc, &sources);
}

/// Finding 5: a slot that rounds to zero pixels would print blank.
#[test]
fn finding5_a_slot_that_rounds_to_zero_pixels_is_refused() {
    let dir = TempDir::new("zeroslot");
    let sources = sources_of(&fixture_files(&dir, 64, 100, 75));
    let spec = CollageSpec {
        mode: CollageMode::ContactSheet {
            cols: 8,
            show_captions: false,
        },
        paper: PaperSize::Letter,
        orientation: Orientation::Portrait,
        dpi: 300,
        spacing_pt: 0.0,
        background_rgba8: [255; 4],
        profile: OutputProfile::Srgb,
        input_count: 64,
    };
    // The collage itself refuses at 1 DPI...
    let low = layout_collage(&CollageSpec {
        dpi: 1,
        ..spec.clone()
    })
    .unwrap_err();
    assert_eq!(low.token(), "layout_bounds", "{low}");
    // ...and so does the planner, for a document that was built at a good DPI
    // and then asked for at 1.
    let mut doc = layout_collage(&spec).unwrap();
    doc.dpi = 1;
    let err = plan_document(&doc, &sources, 64 * MIB).unwrap_err();
    assert_eq!(err.token(), "layout_bounds", "{err}");
    assert!(err.to_string().contains("pixel"), "{err}");
}

/// Finding 7: page points must match the paper, and no pixel size may be
/// cast before it is range checked.
#[test]
fn finding7_page_size_must_match_the_paper_and_be_in_range() {
    let doc = single_page(PaperSize::Letter, 100);
    check_document(&doc, MAX_SLOTS_PER_PAGE).unwrap();
    let mut huge = doc.clone();
    huge.pages[0].width_pt = 1e7;
    let err = check_document(&huge, MAX_SLOTS_PER_PAGE).unwrap_err();
    assert_eq!(err.token(), "layout_bounds", "{err}");
    let mut off = doc.clone();
    off.pages[0].width_pt += 0.02;
    assert_eq!(
        check_document(&off, MAX_SLOTS_PER_PAGE)
            .unwrap_err()
            .token(),
        "layout_bounds"
    );
    let mut close = doc.clone();
    close.pages[0].width_pt += 0.005;
    check_document(&close, MAX_SLOTS_PER_PAGE).unwrap();
    // Landscape pages are the swapped paper.
    let mut wrong = doc.clone();
    wrong.orientation = Orientation::Landscape;
    assert_eq!(
        check_document(&wrong, MAX_SLOTS_PER_PAGE)
            .unwrap_err()
            .token(),
        "layout_bounds"
    );
    // A pixel size beyond u32 never wraps.
    assert_eq!(page_px(1e12, 792.0, 600).0, u32::MAX);
}

/// Finding 3: probing reports the stored size, so a plan for a portrait
/// stored sideways must equal the plan for the same picture stored upright.
/// The width-dependent terms use the longer side, whichever way it lies.
#[test]
fn finding3_plan_is_the_same_for_a_source_and_its_transpose() {
    let dir = TempDir::new("transpose");
    let (wide, tall) = (dir.path("wide.png"), dir.path("tall.png"));
    write_fixture(&wide, 6000, 500, 1);
    write_fixture(&tall, 500, 6000, 1);
    let doc = single_page(PaperSize::Letter, 100);
    let (wide, tall) = (sources_of(&[wide]), sources_of(&[tall]));
    let minimum = |s: &OutputSources| {
        plan_document(&doc, s, 1 << 30)
            .unwrap()
            .minimum_budget_bytes
    };
    let a = plan_document(&doc, &wide, minimum(&wide)).unwrap();
    let b = plan_document(&doc, &tall, minimum(&tall)).unwrap();
    let (sa, sb) = (&a.sources[0], &b.sources[0]);
    assert!(sa.tiled && sb.tiled, "3 MP is tiled under the 24 MiB floor");
    assert_eq!(sa.resample_bytes, sb.resample_bytes);
    assert_eq!(sa.render_peak_bytes, sb.render_peak_bytes);
    // The files differ in size (row framing), so the decode bound differs;
    // only the render terms and the mode are compared.
    assert_eq!(a.mode, b.mode);
}
