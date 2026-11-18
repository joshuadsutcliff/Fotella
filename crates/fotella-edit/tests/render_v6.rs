//! Render version 6: the refined Auto Color white, and the record plumbing.
//! Self-contained: no environment, no user path.

#![allow(clippy::chunks_exact_to_as_chunks, clippy::needless_range_loop)]

#[path = "support/picasa_parity.rs"]
mod picasa_parity;

use fotella_catalog::LosslessIni;
use fotella_edit::{
    auto_color_sampled, auto_color_v6, op_capable, read_record, read_stack, write_record,
    EditError, FinalCropStack, NeutralBalance, Op, OpKind, RenderVersion, StackRecord, REFINE_V6,
};
use picasa_parity::{load_fixture, render_at, FIXTURE_H, FIXTURE_W};

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as u32
    }
}

/// `n` opaque pixels: a `share` of them a noisy surface of colour `base`, the
/// rest dark (outside Picasa's neutral-ish gate).
fn surface(n: usize, share: f64, base: [i32; 3], seed: u64) -> Vec<u8> {
    let mut rng = Lcg(seed);
    let mut v = Vec::with_capacity(n * 4);
    for i in 0..n {
        if (i as f64) < share * n as f64 {
            for c in base {
                v.push((c + (rng.next() % 3) as i32 - 1).clamp(0, 255) as u8);
            }
        } else {
            v.extend_from_slice(&[4, 4, 4]);
        }
        v.push(255);
    }
    v
}

fn spread_of_mean(rgba: &[u8]) -> f64 {
    let mut s = [0f64; 3];
    let n = (rgba.len() / 4) as f64;
    for px in rgba.chunks_exact(4) {
        for c in 0..3 {
            s[c] += f64::from(px[c]);
        }
    }
    let m = s.map(|v| v / n);
    m.iter().cloned().fold(f64::MIN, f64::max) - m.iter().cloned().fold(f64::MAX, f64::min)
}

#[test]
fn the_frozen_constants_are_the_committed_ones() {
    assert_eq!(REFINE_V6.radius, 0.03);
    assert_eq!(REFINE_V6.min_support, 0.40);
    assert_eq!(REFINE_V6.max_iter, 24);
}

#[test]
fn refinement_is_skipped_below_the_minimum_support() {
    // Ten percent of the pixels are a warm surface: under the 40 percent floor.
    let px = surface(4000, 0.10, [140, 128, 128], 1);
    let v5 = auto_color_sampled(&px, true, 1.0);
    assert!(v5.is_some(), "the fixture must have a v5 correction");
    assert_eq!(auto_color_v6(&px, 1.0), v5, "skipped refinement equals v5");
}

#[test]
fn a_dominant_cast_surface_is_neutralised_at_full_precision() {
    let px = surface(6000, 0.9, [135, 128, 122], 2);
    let g = auto_color_v6(&px, 1.0).expect("a cast is corrected");
    let stored = NeutralBalance {
        l: (g.l * 1e4).round() / 1e4,
        m: (g.m * 1e4).round() / 1e4,
        s: (g.s * 1e4).round() / 1e4,
    };
    let (w, h) = (6000u32, 1u32);
    let out = render_at(RenderVersion::V6, &[Op::NeutralBalance(stored)], w, h, &px).2;
    let surf = &px[..(0.9 * 6000.0) as usize * 4];
    let outs = &out[..surf.len()];
    assert!(spread_of_mean(surf) > 10.0);
    assert!(
        spread_of_mean(outs) < 2.0,
        "mean spread after v6: {}",
        spread_of_mean(outs)
    );
}

#[test]
fn neutral_grey_is_an_exact_no_op() {
    let px = surface(2000, 1.0, [100, 100, 100], 3);
    let grey: Vec<u8> = px
        .chunks_exact(4)
        .flat_map(|p| [p[1], p[1], p[1], 255])
        .collect();
    assert_eq!(auto_color_v6(&grey, 1.0), None);
}

#[test]
fn the_estimator_is_deterministic_and_pixel_order_free() {
    let mut px = surface(3000, 0.8, [135, 128, 120], 4);
    let a = auto_color_v6(&px, 1.0);
    let mut chunks: Vec<[u8; 4]> = px
        .chunks_exact(4)
        .map(|p| [p[0], p[1], p[2], p[3]])
        .collect();
    chunks.reverse();
    px = chunks.into_iter().flatten().collect();
    let b = auto_color_v6(&px, 1.0);
    // Pixel order only changes float summation order: the stored four-decimal
    // gains agree.
    let r = |g: Option<NeutralBalance>| g.map(|g| [g.l, g.m, g.s].map(|v| (v * 1e4).round()));
    assert_eq!(r(a), r(b));
}

#[test]
fn v6_renders_exactly_as_v5_for_the_same_ops() {
    let src = load_fixture();
    let ops = [Op::NeutralBalance(NeutralBalance {
        l: 1.03,
        m: 0.99,
        s: 0.95,
    })];
    let v5 = render_at(RenderVersion::V5, &ops, FIXTURE_W, FIXTURE_H, &src).2;
    let v6 = render_at(RenderVersion::V6, &ops, FIXTURE_W, FIXTURE_H, &src).2;
    assert_eq!(v5, v6);
}

#[test]
fn v6_record_round_trips_through_the_sidecar() {
    let mut stack = FinalCropStack::empty_v6();
    stack
        .set(Op::NeutralBalance(NeutralBalance {
            l: 1.01,
            m: 0.99,
            s: 0.97,
        }))
        .unwrap();
    let record = StackRecord::V3(stack);
    assert_eq!(record.render_version(), RenderVersion::V6);
    assert_eq!(record.schema_version(), 6);
    let mut ini = LosslessIni::default();
    write_record(&mut ini, "a.jpg", &record);
    let text = ini.to_string_lossless();
    assert!(text.contains("schema_version=6") && text.contains("render_version=6"));
    let back = read_record(&ini, "a.jpg").unwrap();
    assert_eq!(back.render_version(), RenderVersion::V6);
    assert_eq!(back, record);
    // The version 1 loader refuses it, as it does versions 3 and 5.
    assert!(matches!(
        read_stack(&ini, "a.jpg"),
        Err(EditError::WrongRenderVersion { found: 6, .. })
    ));
}

#[test]
fn only_an_untouched_v5_record_starts_v6() {
    let empty = FinalCropStack::empty_parity();
    let v6 = empty.start_v6().expect("untouched v5 starts v6");
    assert_eq!(v6.render_version(), RenderVersion::V6);
    let mut touched = FinalCropStack::empty_parity();
    touched.set(Op::Saturation(0.2)).ok();
    assert!(touched.start_v6().is_none());
    assert!(
        FinalCropStack::default().start_v6().is_none(),
        "v3 stays v3"
    );
    assert!(v6.start_v6().is_none(), "v6 is already v6");
}

#[test]
fn v6_holds_every_op_v5_holds_and_no_retouch() {
    for kind in OpKind::ALL {
        assert_eq!(
            op_capable(RenderVersion::V6, kind),
            op_capable(RenderVersion::V5, kind),
            "{kind:?}"
        );
    }
}
