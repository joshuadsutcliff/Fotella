//! Ordinary photo sizes complete under a roomy governor.

mod common;

use std::time::Instant;

use common::*;
use fotella_core::{CancelToken, MemoryGovernor};
use fotella_print::layout::*;
use fotella_print::*;

fn run(w: u32, h: u32) {
    let dir = TempDir::new("large");
    let path = dir.path("big.png");
    write_fixture(&path, w, h, 1);
    let sources = sources_of(&[path]);
    let doc = small_doc(100, PrintTemplate::Single, 1);
    let governor = MemoryGovernor::new(1 << 30).unwrap();
    let cancel = CancelToken::new();
    let started = Instant::now();
    let plan = plan_document(&doc, &sources, 1 << 30).unwrap();
    let permit = admit_document(&governor, &plan, &cancel).unwrap();
    let mut composer = BandComposer::new(&doc, &sources, &permit).unwrap();
    let mut bands = 0;
    while let Some(b) = composer.next_band(&cancel).unwrap() {
        bands += 1;
        drop(b);
    }
    let summary = composer.finish(&cancel).unwrap();
    eprintln!(
        "{w}x{h}: {bands} bands, peak leased {} bytes, plan {} bytes, mode {:?}, {:?}",
        summary.peak_leased_bytes,
        plan.peak_bytes,
        plan.mode,
        started.elapsed()
    );
    assert_eq!(bands, 5);
}

#[test]
fn twelve_megapixel_source_completes_under_a_1gib_governor() {
    run(4000, 3000);
}

#[test]
fn twenty_four_megapixel_source_completes_under_a_1gib_governor() {
    run(6000, 4000);
}
