//! Picasa-parity measurement helpers.
//!
//! The fixture `tests/fixtures/picasa_parity/test1_256x192.png` is a 4x4 box
//! average of the 1024x768 test photo `test1.jpg` the Picasa dossier uses, so
//! the frame mean of every channel is preserved and a per-channel mean change
//! (dmean) measured here matches the full-size one to within rounding.
//!
//! Included by `#[path]` from the tests that use it.

#![allow(dead_code)]

use fotella_edit::{
    apply, migrate_final_crop, promote_v1_to_final_crop, render, EditStack, FinalCropStack,
    FloatStack, Op, RenderVersion, Rendered, StackRecord,
};

/// The fixture width and height.
pub const FIXTURE_W: u32 = 256;
pub const FIXTURE_H: u32 = 192;
/// Source identity handed to the renderer, so seeded ops are deterministic.
pub const SOURCE_ID: u64 = 0x5EED;

/// The fixture file, embedded so a test in another crate can include this helper.
pub const FIXTURE_PNG: &[u8] = include_bytes!("../fixtures/picasa_parity/test1_256x192.png");

/// The fixture as RGBA8, `FIXTURE_W` by `FIXTURE_H`.
pub fn load_fixture() -> Vec<u8> {
    let img = image::load_from_memory(FIXTURE_PNG)
        .expect("fixture decodes")
        .to_rgba8();
    assert_eq!((img.width(), img.height()), (FIXTURE_W, FIXTURE_H));
    img.into_raw()
}

/// Render `ops` over `rgba` (`width` by `height`) as a record of `version`.
/// Returns the output RGBA8 and its size.
pub fn render_at(
    version: RenderVersion,
    ops: &[Op],
    width: u32,
    height: u32,
    rgba: &[u8],
) -> (u32, u32, Vec<u8>) {
    let record = match version {
        RenderVersion::V1 | RenderVersion::V4 => {
            let stack = EditStack::from_ops(ops.iter().cloned())
                .expect("ops valid")
                .with_parity(version == RenderVersion::V4);
            let (w, h, out) = apply(&stack, width, height, rgba, SOURCE_ID);
            return (w, h, out);
        }
        RenderVersion::V2 => {
            StackRecord::V2(FloatStack::from_ops(ops.iter().cloned()).expect("ops valid"))
        }
        RenderVersion::V3 => {
            let v2 = StackRecord::V2(FloatStack::from_ops(ops.iter().cloned()).expect("ops valid"));
            migrate_final_crop(&v2, width, height).expect("migrates")
        }
        // A version 4 stack promotes to version 5.
        RenderVersion::V5 => {
            let stack = EditStack::from_ops(ops.iter().cloned())
                .expect("ops valid")
                .with_parity(true);
            promote_v1_to_final_crop(&stack, width, height).expect("v5 can hold the ops")
        }
        // Version 6 is version 5's pipeline with a new Auto Color estimator.
        RenderVersion::V6 => {
            let mut stack = FinalCropStack::empty_v6();
            stack
                .set_group(ops.iter().cloned())
                .expect("v6 can hold the ops");
            StackRecord::V3(stack)
        }
    };
    assert_eq!(record.render_version(), version);
    match render(&record, width, height, rgba, SOURCE_ID).expect("renders") {
        Rendered::Float(img) => (img.width(), img.height(), img.to_srgb8()),
        Rendered::Byte {
            width,
            height,
            rgba,
        } => (width, height, rgba),
    }
}

/// Render `ops` over the fixture at `version`.
pub fn render_fixture(version: RenderVersion, ops: &[Op]) -> Vec<u8> {
    let src = load_fixture();
    let (w, h, out) = render_at(version, ops, FIXTURE_W, FIXTURE_H, &src);
    assert_eq!((w, h), (FIXTURE_W, FIXTURE_H));
    out
}

/// Per-channel (R, G, B) mean of `out` minus mean of `src`, in 8-bit levels.
pub fn dmean(src: &[u8], out: &[u8]) -> [f64; 3] {
    assert_eq!(src.len(), out.len());
    let n = (src.len() / 4) as f64;
    let mut d = [0.0f64; 3];
    for (s, o) in src.as_chunks::<4>().0.iter().zip(out.as_chunks::<4>().0) {
        for c in 0..3 {
            d[c] += o[c] as f64 - s[c] as f64;
        }
    }
    d.map(|v| v / n)
}

/// dmean of rendering `ops` over the fixture at `version`.
pub fn fixture_dmean(version: RenderVersion, ops: &[Op]) -> [f64; 3] {
    dmean(&load_fixture(), &render_fixture(version, ops))
}

/// Mean absolute difference over R, G and B between two RGBA8 buffers.
pub fn mad(a: &[u8], b: &[u8]) -> f64 {
    assert_eq!(a.len(), b.len());
    let (mut sum, mut n) = (0u64, 0u64);
    for (x, y) in a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0) {
        for c in 0..3 {
            sum += (x[c] as i32 - y[c] as i32).unsigned_abs() as u64;
            n += 1;
        }
    }
    sum as f64 / n as f64
}

/// Assert each channel of `got` is within `tol` of `want`.
pub fn assert_dmean_within(got: [f64; 3], want: [f64; 3], tol: f64) {
    for c in 0..3 {
        assert!(
            (got[c] - want[c]).abs() <= tol,
            "channel {c}: dmean {:.2} vs Picasa {:.2} (tolerance {tol}); got {got:?} want {want:?}",
            got[c],
            want[c]
        );
    }
}
