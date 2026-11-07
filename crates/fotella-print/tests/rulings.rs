//! Conductor rulings on P6A-I1: shared mode and yielding, stored edit
//! records, deterministic captions with `.notdef`.

mod common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use common::*;
use fotella_core::cancel::AdmissionMode;
use fotella_core::{CancelToken, MemoryGovernor};
use fotella_edit::sidecar::record_sidecar_bytes;
use fotella_edit::{FloatStack, Op, StackRecord};
use fotella_print::layout::*;
use fotella_print::*;

const MIB: u64 = 1 << 20;

#[test]
fn contiguous_sources_run_shared_and_an_exclusive_waiter_gets_in_mid_job() {
    let dir = TempDir::new("yield");
    let sources = sources_of(&fixture_files(&dir, 4, 1000, 750));
    let doc = small_doc(300, PrintTemplate::MultiUp { rows: 2, cols: 2 }, 4);
    let governor = MemoryGovernor::new(512 * MIB).unwrap();
    let plan = plan_document(&doc, &sources, 512 * MIB).unwrap();
    assert_eq!(plan.mode, AdmissionMode::Shared);
    assert!(plan.sources.iter().all(|s| !s.tiled));
    let cancel = CancelToken::new();
    let permit = admit_document(&governor, &plan, &cancel).unwrap();
    assert_eq!(permit.mode(), AdmissionMode::Shared);
    let job_done = AtomicBool::new(false);
    let waiter_saw_job_running = AtomicBool::new(false);
    let waiter_in = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(400));
            let held = governor.exclusive_job();
            waiter_saw_job_running.store(!job_done.load(Ordering::SeqCst), Ordering::SeqCst);
            waiter_in.store(true, Ordering::SeqCst);
            drop(held);
        });
        let mut composer = BandComposer::new(&doc, &sources, &permit).unwrap();
        let mut bands = 0;
        while let Some(band) = composer.next_band(&cancel).unwrap() {
            bands += 1;
            drop(band);
        }
        job_done.store(true, Ordering::SeqCst);
        assert_eq!(bands, 13);
        composer.finish(&cancel).unwrap();
    });
    assert!(waiter_in.load(Ordering::SeqCst));
    assert!(
        waiter_saw_job_running.load(Ordering::SeqCst),
        "the exclusive waiter got in only after the job had finished"
    );
}

fn mean_rgb(rgb: &[u8]) -> [f64; 3] {
    let mut sum = [0u64; 3];
    for p in rgb.as_chunks::<3>().0 {
        for c in 0..3 {
            sum[c] += u64::from(p[c]);
        }
    }
    let n = (rgb.len() / 3) as f64;
    [sum[0] as f64 / n, sum[1] as f64 / n, sum[2] as f64 / n]
}

fn page_rgb(doc: &LayoutDocument, sources: &OutputSources) -> Vec<u8> {
    let governor = MemoryGovernor::new(256 * MIB).unwrap();
    let plan = plan_document(doc, sources, 256 * MIB).unwrap();
    let permit = admit_document(&governor, &plan, &CancelToken::new()).unwrap();
    let cancel = CancelToken::new();
    let mut composer = BandComposer::new(doc, sources, &permit).unwrap();
    let mut page = Vec::new();
    while let Some(band) = composer.next_band(&cancel).unwrap() {
        page.extend_from_slice(band.rgb());
    }
    composer.finish(&cancel).unwrap();
    page
}

#[test]
fn a_stored_exposure_edit_brightens_the_slot_and_a_malformed_record_is_refused() {
    let dir = TempDir::new("record");
    let path = dir.path("edited.png");
    write_fixture(&path, 600, 450, 2);
    let doc = small_doc(100, PrintTemplate::Single, 1);

    let identity = sources_of(std::slice::from_ref(&path));
    let before = page_rgb(&doc, &identity);

    let record = StackRecord::V2(FloatStack::from_ops(vec![Op::Exposure(0.8)]).unwrap());
    let mut edited = sources_of(std::slice::from_ref(&path));
    edited.0[0].edit_record = record_sidecar_bytes("edited.png", &record);
    assert!(!edited.0[0].edit_record.is_empty());
    let after = page_rgb(&doc, &edited);
    assert_eq!(before.len(), after.len());

    let (m0, m1) = (mean_rgb(&before), mean_rgb(&after));
    eprintln!("slot mean before {m0:?}, after +0.8 stops {m1:?}");
    // More exposure never darkens a channel, and the picture as a whole is
    // clearly brighter. The page margin is white in both, so the gain is
    // measured over the whole page and is smaller than the photo's own.
    for c in 0..3 {
        assert!(m1[c] >= m0[c], "channel {c} got darker");
    }
    assert!(m1.iter().sum::<f64>() > m0.iter().sum::<f64>() + 6.0);
    // Pixel by pixel nothing gets darker beyond rounding.
    assert!(before
        .iter()
        .zip(&after)
        .all(|(b, a)| i32::from(*a) >= i32::from(*b) - 1));

    let mut malformed = sources_of(std::slice::from_ref(&path));
    malformed.0[0].edit_record = vec![0xff, 0xfe, 0x00];
    let err = plan_document(&doc, &malformed, 256 * MIB).unwrap_err();
    assert_eq!(err.token(), "source_decode", "{err}");
}

// ---- captions never reach host fonts ---------------------------------

const REGULAR: &[u8] =
    include_bytes!("../../fotella-edit/assets/fonts/liberation-2.1.5/LiberationSans-Regular.ttf");

fn be16(b: &[u8], at: usize) -> usize {
    usize::from(u16::from_be_bytes([b[at], b[at + 1]]))
}

/// Whether the font's format 4 (Windows Unicode BMP) cmap maps `c`.
fn font_has(c: u32) -> bool {
    let tables = be16(REGULAR, 4);
    let cmap = (0..tables)
        .map(|i| 12 + 16 * i)
        .find(|&r| &REGULAR[r..r + 4] == b"cmap")
        .map(|r| u32::from_be_bytes(REGULAR[r + 8..r + 12].try_into().unwrap()) as usize)
        .unwrap();
    let sub = (0..be16(REGULAR, cmap + 2))
        .map(|i| cmap + 4 + 8 * i)
        .find(|&r| be16(REGULAR, r) == 3 && be16(REGULAR, r + 2) == 1)
        .map(|r| cmap + u32::from_be_bytes(REGULAR[r + 4..r + 8].try_into().unwrap()) as usize)
        .expect("a Windows Unicode BMP subtable");
    assert_eq!(be16(REGULAR, sub), 4, "format 4");
    let segs = be16(REGULAR, sub + 6) / 2;
    let (end, start) = (sub + 14, sub + 16 + 2 * segs);
    let (delta, range) = (start + 2 * segs, start + 4 * segs);
    let c = c as usize;
    for i in 0..segs {
        if c <= be16(REGULAR, end + 2 * i) {
            if c < be16(REGULAR, start + 2 * i) {
                return false;
            }
            let ro = be16(REGULAR, range + 2 * i);
            let gid = if ro == 0 {
                (c + be16(REGULAR, delta + 2 * i)) & 0xffff
            } else {
                let g = be16(
                    REGULAR,
                    range + 2 * i + ro + 2 * (c - be16(REGULAR, start + 2 * i)),
                );
                if g == 0 {
                    0
                } else {
                    (g + be16(REGULAR, delta + 2 * i)) & 0xffff
                }
            };
            return gid != 0;
        }
    }
    false
}

fn strip(rgb: &[u8], page_w: usize, rect: PxRect, h: usize) -> Vec<[u8; 3]> {
    let mut out = Vec::new();
    for y in (rect.y + rect.h) as usize - h..(rect.y + rect.h) as usize {
        for x in rect.x as usize..(rect.x + rect.w) as usize {
            let at = (y * page_w + x) * 3;
            out.push([rgb[at], rgb[at + 1], rgb[at + 2]]);
        }
    }
    out
}

#[test]
fn notdef_two_code_points_absent_from_liberation_sans_draw_the_same_blank_free_strip() {
    assert!(
        font_has(u32::from('A')),
        "the cmap reader finds a mapped letter"
    );
    assert!(!font_has(0x4E2D), "U+4E2D is absent from Liberation Sans");
    assert!(!font_has(0x0E01), "U+0E01 is absent from Liberation Sans");

    let dir = TempDir::new("notdef");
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
    doc.pages[0].slots[0].caption = Some("\u{4E2D}".into());
    doc.pages[0].slots[1].caption = Some("\u{0E01}".into());
    doc.pages[0].slots[2].caption = Some("A".into());
    let page = page_rgb(&doc, &sources);
    let size = (850u32, 1100u32);
    let rect = |i: usize| slot_px_rect(doc.margins, doc.pages[0].slots[i].rect_pt, 100, size);
    let h = 19usize;
    let (a, b, letter) = (
        strip(&page, 850, rect(0), h),
        strip(&page, 850, rect(1), h),
        strip(&page, 850, rect(2), h),
    );
    let ink = |s: &[[u8; 3]]| s.iter().filter(|p| **p != [255, 255, 255]).count();
    eprintln!(
        "ink: U+4E2D {}, U+0E01 {}, 'A' {}",
        ink(&a),
        ink(&b),
        ink(&letter)
    );
    assert_eq!(
        a, b,
        "two absent code points draw identical pixels (.notdef)"
    );
    assert!(ink(&a) > 20, "the .notdef strip is not blank");
    assert_ne!(a, letter, ".notdef differs from a mapped letter");
}
