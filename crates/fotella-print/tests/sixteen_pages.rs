//! P6A-I1 gate item: successful completion of 16 pages at 300 DPI from 64
//! distinct files under a 64 MiB governor.

mod common;

use std::time::Instant;

use common::*;
use fotella_core::{CancelToken, MemoryGovernor};
use fotella_print::layout::*;
use fotella_print::*;

const MIB: u64 = 1 << 20;

#[test]
fn sixteen_pages_300dpi_letter_2x2_from_64_files_completes_under_64mib() {
    let dir = TempDir::new("sixteen");
    let made = Instant::now();
    let mut paths = Vec::new();
    for i in 0..64u32 {
        let path = dir.path(&format!("photo-{i:02}.png"));
        // Distinct files, all at least 1000 x 750. File 5 is larger so that
        // it takes the tiled path.
        let (w, h) = match i {
            5 => (2000, 1500),
            i if i % 3 == 0 => (1000, 750),
            i if i % 3 == 1 => (1200, 900),
            _ => (750 + 250, 1000 + 250),
        };
        write_fixture(&path, w, h, i);
        paths.push(path);
    }
    let sources = sources_of(&paths);
    eprintln!("fixtures written in {:?}", made.elapsed());

    let doc = layout_template(&TemplateSpec {
        paper: PaperSize::Letter,
        orientation: Orientation::Portrait,
        margins: MarginPt {
            top: 36.0,
            right: 36.0,
            bottom: 36.0,
            left: 36.0,
        },
        dpi: 300,
        spacing_pt: 12.0,
        background_rgba8: [255, 255, 255, 255],
        profile: OutputProfile::Srgb,
        template: PrintTemplate::MultiUp { rows: 2, cols: 2 },
        fit: FitMode::Contain,
        input_count: 64,
    })
    .unwrap();
    assert_eq!(doc.pages.len(), 16);

    let plan = plan_document(&doc, &sources, 64 * (1 << 20)).unwrap();
    eprintln!("plan: {plan:#?}");
    assert!(
        plan.sources.iter().any(|s| s.tiled),
        "one source takes the tiled path"
    );
    assert!(plan.peak_bytes <= 64 * MIB, "the plan fits the governor");

    let governor = MemoryGovernor::new(64 * MIB).unwrap();
    let cancel = CancelToken::new();
    let permit = admit_document(&governor, &plan, &cancel).unwrap();
    let mut composer = BandComposer::new(&doc, &sources, &permit).unwrap();
    let started = Instant::now();
    let mut seen = Vec::new();
    let mut inked = 0u64;
    while let Some(band) = composer.next_band(&cancel).unwrap() {
        assert_eq!(band.width, 2550);
        assert!(band.rows <= BAND_ROWS && band.rows > 0);
        assert_eq!(band.first_row, band.band_index * BAND_ROWS);
        assert_eq!(
            band.rgb().len(),
            band.width as usize * band.rows as usize * 3
        );
        assert!(band.capacity_bytes() as u64 <= band.leased_bytes());
        if band
            .rgb()
            .as_chunks::<3>()
            .0
            .iter()
            .any(|p| *p != [255, 255, 255])
        {
            inked += 1;
        }
        seen.push((band.page_index, band.band_index));
    }
    let expected: Vec<(usize, u32)> = (0..16).flat_map(|p| (0..13).map(move |b| (p, b))).collect();
    assert_eq!(seen, expected, "every band of every page arrives, in order");
    assert_eq!(seen.len() as u64, plan.bands);
    assert!(inked >= 16 * 11, "bands carry pictures: {inked}");
    let stats = composer.stats();
    let summary = composer.finish(&cancel).unwrap();
    eprintln!(
        "16 pages composed in {:?}; measured peak leased {} bytes ({:.2} MiB) of plan {} ({:.2} MiB); longest band {:?}; longest photo {:?}; photos {}",
        started.elapsed(),
        summary.peak_leased_bytes,
        summary.peak_leased_bytes as f64 / MIB as f64,
        plan.peak_bytes,
        plan.peak_bytes as f64 / MIB as f64,
        stats.longest_band,
        stats.longest_photo,
        stats.photos,
    );
    assert!(summary.peak_leased_bytes > 0);
    assert!(summary.peak_leased_bytes <= 48 * MIB);
    assert!(summary.peak_leased_bytes <= plan.peak_bytes);
    assert_eq!(stats.photos, 64);
    drop(permit);
    assert!(governor.snapshot().is_settled(), "every lease came back");
}
