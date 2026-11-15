//! Increment 6 independent reference checks for the render v2 float kernels.
//!
//! `increment6_safety.rs` compares the v2 graph with the very kernels it calls,
//! which proves the wiring but not the kernels. This file supplies evidence that
//! does not come from calling a kernel twice: hand-written permutations,
//! hand-derived sampling positions, an independently restated noise generator,
//! hand-computed v1 bytes, and source-derived contracts (alpha discipline,
//! rejection before any pixel is touched).
//!
//! # Divergence register (intended v1 -> v2 differences; NOT asserted here)
//!
//! Each item was confirmed against source on 2026-10-21.
//!
//! 1. Contrast pivot. v1 pivots gamma-encoded bytes about 0.5:
//!    `crates/fotella-edit/src/render.rs:741` `(v - 0.5) * mult + 0.5`.
//!    v2 pivots linear light about scene middle grey 0.18:
//!    `crates/fotella-image/src/float/tone.rs:18` (`CONTRAST_PIVOT = 0.18`),
//!    applied at `tone.rs:78-87`. Matches the register.
//! 2. Saturation luminance. v1 uses Rec.601 luma on gamma bytes:
//!    `render.rs:767-777` (`0.299 r + 0.587 g + 0.114 b`, line 772).
//!    v2 uses Rec.709 luminance on linear light: `tone.rs:224-235` via
//!    `ops::luminance` (`crates/fotella-image/src/ops.rs:1423-1425`,
//!    `0.2126/0.7152/0.0722`). Matches the register.
//! 3. Levels clamping. v1 `ops::levels` clamps every channel to `[0, 1]`:
//!    `ops.rs:697-703`. v2 does not clamp: `tone.rs:53-74`. Refinement: v1
//!    levels already runs in linear light (`ops.rs:692`, `map_linear_rgb`), so
//!    removing the clamp is the ONLY difference; it is not a gamma-vs-linear
//!    change. Matches the register with that refinement.
//! 4. Straighten interpolation. v1 interpolates straight (non-premultiplied)
//!    RGBA on gamma-encoded bytes and rounds: `render.rs:653-717` (bilinear at
//!    680-699). v2 interpolates premultiplied linear RGB and alpha in f64, then
//!    divides by alpha: `crates/fotella-image/src/float/geometry.rs:113-180`
//!    (premultiply at 138-142, divide at 162-167). The canvas size, sampling grid
//!    and boundary rule are the same expressions (`render.rs:642-648` vs
//!    `geometry.rs:93-100`; `render.rs:706-711` vs `geometry.rs:172-177`).
//!    Matches the register.
//! 5. Exposure and white balance as linear gains. v1 exposure multiplies
//!    gamma bytes by `2^stops` and rounds/clamps: `render.rs:724-731`. v2
//!    multiplies linear light by `2^stops`, unclamped:
//!    `crates/fotella-image/src/linear.rs:345-370`. v1 white balance ADDS
//!    `0.3 * shift` code values to R and subtracts from B: `render.rs:753-760`.
//!    v2 is a multiplicative von Kries gain `g = 2^(0.7 * shift / 100)` on R
//!    and `1/g` on B in linear light: `tone.rs:164-183`. Matches the register.
//!
//! No register item contradicts source.

use fotella_edit::{
    apply, neutral_balance_from_sample, render, CropRect, EditError, EditStack, FilmGrain,
    FilteredBw, Flip, FloatStack, FocalBw, Frame, Glow, GraduatedTint, Levels, Op, OpKind, Patch,
    RedEye, Rendered, RetouchStack, Rotate, SoftFocus, StackRecord, TextBox, Tint, Vignette,
};
use fotella_image::float::{composite, effects, geometry, tone};
use fotella_image::ops::{NeutralBalance, TextLayer};
use fotella_image::{LinearImage, LinearImageError};

type Px = [f32; 4];

fn img(w: u32, h: u32, px: Vec<Px>) -> LinearImage {
    LinearImage::from_linear_rgba(w, h, px).unwrap()
}

/// Every channel of every pixel as raw bits, so `0.0` vs `-0.0` and NaN
/// payloads are not hidden by `PartialEq`.
fn bits_of(px: &[Px]) -> Vec<[u32; 4]> {
    px.iter().map(|p| p.map(f32::to_bits)).collect()
}

fn bits(image: &LinearImage) -> Vec<[u32; 4]> {
    bits_of(image.pixels())
}

fn alpha_bits(image: &LinearImage) -> Vec<u32> {
    image.pixels().iter().map(|p| p[3].to_bits()).collect()
}

fn rgb_bits(image: &LinearImage) -> Vec<[u32; 3]> {
    image
        .pixels()
        .iter()
        .map(|p| [p[0].to_bits(), p[1].to_bits(), p[2].to_bits()])
        .collect()
}

// ---------------------------------------------------------------------------
// 1. Exactness: rotate, crop, straighten
// ---------------------------------------------------------------------------

// 3x2 asymmetric source. Every channel value is unique and alpha varies.
//   row 0:  A B C
//   row 1:  D E F
const A: Px = [0.01, 0.02, 0.03, 0.0];
const B: Px = [0.11, 0.12, 0.13, 0.5];
const C: Px = [0.21, 0.22, 0.23, 1.0];
const D: Px = [0.31, 0.32, 0.33, 0.25];
const E: Px = [0.41, 0.42, 0.43, 0.75];
const F: Px = [0.51, 0.52, 0.53, 0.125];

fn abc_def() -> LinearImage {
    img(3, 2, vec![A, B, C, D, E, F])
}

#[test]
fn rotate_cw90_hand_permutation_exact() {
    let out = geometry::rotate(&abc_def(), geometry::QuarterTurn::Cw90);
    assert_eq!((out.width(), out.height()), (2, 3));
    // Clockwise: the left column read bottom-up becomes the top row.
    //   D A
    //   E B
    //   F C
    assert_eq!(bits(&out), bits_of(&[D, A, E, B, F, C]));
}

#[test]
fn rotate_cw180_hand_permutation_exact() {
    let out = geometry::rotate(&abc_def(), geometry::QuarterTurn::Cw180);
    assert_eq!((out.width(), out.height()), (3, 2));
    //   F E D
    //   C B A
    assert_eq!(bits(&out), bits_of(&[F, E, D, C, B, A]));
}

#[test]
fn rotate_cw270_hand_permutation_exact() {
    let out = geometry::rotate(&abc_def(), geometry::QuarterTurn::Cw270);
    assert_eq!((out.width(), out.height()), (2, 3));
    //   C F
    //   B E
    //   A D
    assert_eq!(bits(&out), bits_of(&[C, F, B, E, A, D]));
}

#[test]
fn rotate_compositions_are_exact_identities() {
    use geometry::QuarterTurn::*;
    let src = abc_def();
    let back = geometry::rotate(&geometry::rotate(&src, Cw90), Cw270);
    assert_eq!(bits(&back), bits(&src));
    let back = geometry::rotate(&geometry::rotate(&src, Cw180), Cw180);
    assert_eq!(bits(&back), bits(&src));
    let mut cur = src.clone();
    for _ in 0..4 {
        cur = geometry::rotate(&cur, Cw90);
    }
    assert_eq!((cur.width(), cur.height()), (3, 2));
    assert_eq!(bits(&cur), bits(&src));
}

/// 4x3 source, index i = y * 4 + x, all channels unique, alpha varying.
fn q() -> Vec<Px> {
    (0..12)
        .map(|i| {
            let f = i as f32;
            [
                0.0625 * f + 0.001,
                -0.25 * f - 0.002,
                1.5 + 0.125 * f,
                [0.0, 0.5, 1.0, 0.25][i % 4],
            ]
        })
        .collect()
}

#[test]
fn crop_hand_windows_exact() {
    let p = q();
    let src = img(4, 3, p.clone());

    // Interior 2x2 window at (1, 1): pixels 5, 6 / 9, 10.
    let out = geometry::crop(&src, 1, 1, 2, 2).unwrap();
    assert_eq!((out.width(), out.height()), (2, 2));
    assert_eq!(bits(&out), bits_of(&[p[5], p[6], p[9], p[10]]));

    // 3x1 strip at (1, 2): pixels 9, 10, 11.
    let out = geometry::crop(&src, 1, 2, 3, 1).unwrap();
    assert_eq!((out.width(), out.height()), (3, 1));
    assert_eq!(bits(&out), bits_of(&[p[9], p[10], p[11]]));

    // 1x3 column at (3, 0): pixels 3, 7, 11.
    let out = geometry::crop(&src, 3, 0, 1, 3).unwrap();
    assert_eq!((out.width(), out.height()), (1, 3));
    assert_eq!(bits(&out), bits_of(&[p[3], p[7], p[11]]));

    // Full window is an exact copy.
    let out = geometry::crop(&src, 0, 0, 4, 3).unwrap();
    assert_eq!(bits(&out), bits_of(&p));
}

#[test]
fn crop_rejects_bad_windows_and_leaves_input_untouched() {
    let src = img(4, 3, q());
    let before = bits(&src);
    assert!(matches!(
        geometry::crop(&src, 0, 0, 0, 2),
        Err(LinearImageError::ZeroDimension { .. })
    ));
    assert!(matches!(
        geometry::crop(&src, 3, 0, 2, 1),
        Err(LinearImageError::DimensionMismatch { .. })
    ));
    assert!(matches!(
        geometry::crop(&src, u32::MAX, 0, 2, 1),
        Err(LinearImageError::DimensionMismatch { .. })
    ));
    assert_eq!(bits(&src), before);
}

#[test]
fn crop_rejects_window_far_outside_on_both_axes_without_panicking() {
    // geometry.rs:53-57 documents that "a window that leaves the image is
    // rejected with DimensionMismatch". The bounds check itself is done in u64
    // (geometry.rs:66-67), but the error's `actual` field is computed in usize
    // as (x0 + w) * (y0 + h) (geometry.rs:72). With x0 = y0 = u32::MAX and
    // w = h = 2 that is (2^32 + 1)^2 > u64::MAX, which overflows (a panic in
    // debug and test builds) instead of returning the documented Err.
    let src = img(4, 3, q());
    let before = bits(&src);
    let got = std::panic::catch_unwind(|| geometry::crop(&src, u32::MAX, u32::MAX, 2, 2));
    assert!(
        matches!(got, Ok(Err(LinearImageError::DimensionMismatch { .. }))),
        "crop with x0 = y0 = u32::MAX must return DimensionMismatch, got {got:?}"
    );
    assert_eq!(bits(&src), before);
}

#[test]
fn rotate_none_through_render_v2_is_exact_identity() {
    // `Rotate::None` is an identity op: `EditStack::set` drops identities
    // (record.rs:147) and `render_float` also skips it (render.rs:884). Either
    // way the v2 output must be the decoded source, bit for bit.
    let (w, h) = (3u32, 2u32);
    let rgba: Vec<u8> = (0..w * h * 4).map(|i| (i * 11 + 7) as u8).collect();
    let record = StackRecord::V2(FloatStack::from_ops([Op::Rotate(Rotate::None)]).unwrap());
    let Rendered::Float(out) = render(&record, w, h, &rgba, 1).unwrap() else {
        panic!("v2 record must render Float");
    };
    let decoded = LinearImage::from_srgb8(w, h, &rgba).unwrap();
    assert_eq!((out.width(), out.height()), (w, h));
    assert_eq!(bits(&out), bits(&decoded));
}

#[test]
fn straighten_size_hand_computed() {
    // nw = ceil(w|cos| + h|sin|), nh = ceil(w|sin| + h|cos|), min 1.
    // 30 deg, 4x3: 4*0.8660 + 3*0.5 = 4.964 -> 5 ; 4*0.5 + 3*0.8660 = 4.598 -> 5
    assert_eq!(geometry::straighten_size(4, 3, 30.0), (5, 5));
    assert_eq!(geometry::straighten_size(4, 3, -30.0), (5, 5));
    // 45 deg, 4x4: 8 * 0.7071 = 5.657 -> 6
    assert_eq!(geometry::straighten_size(4, 4, 45.0), (6, 6));
    // 1 deg, 2x2: 2 * (0.99985 + 0.01745) = 2.0346 -> 3
    assert_eq!(geometry::straighten_size(2, 2, 1.0), (3, 3));
    // 1 deg, 4x4: 4 * 1.01730 = 4.069 -> 5
    assert_eq!(geometry::straighten_size(4, 4, 1.0), (5, 5));
    // 0.5 deg, 1x1: 0.99996 + 0.00873 = 1.0087 -> 2
    assert_eq!(geometry::straighten_size(1, 1, 0.5), (2, 2));
    // 0 deg is the source size (cos 0 = 1 and sin 0 = 0 exactly).
    assert_eq!(geometry::straighten_size(4, 3, 0.0), (4, 3));

    for (w, h, deg, want) in [(4u32, 3u32, 30.0f32, (5u32, 5u32)), (4, 4, 45.0, (6, 6))] {
        let out = geometry::straighten(
            &img(w, h, vec![[0.3, 0.2, 0.1, 1.0]; (w * h) as usize]),
            deg,
        )
        .unwrap();
        assert_eq!((out.width(), out.height()), want);
    }
}

#[test]
fn straighten_zero_degrees_is_bit_identical_clone() {
    // geometry.rs:120-122 claims zero degrees returns a clone.
    let src = abc_def();
    let out = geometry::straighten(&src, 0.0).unwrap();
    assert_eq!((out.width(), out.height()), (3, 2));
    assert_eq!(bits(&out), bits(&src));
}

#[test]
fn straighten_one_pixel_source_boundary_rule_exact() {
    // 1x1 at 0.5 deg grows to 2x2 (dst centre 1.0, src centre 0.5). The source
    // coordinate of every destination centre is (+-0.5 cos +-0.5 sin, ...),
    // never exactly 0, and the source domain is 0..=w-1 = 0..=0. So every
    // destination pixel is outside and must be exactly [0, 0, 0, 0] (v1's rule).
    let src = img(1, 1, vec![[0.7, 0.6, 0.5, 1.0]]);
    let out = geometry::straighten(&src, 0.5).unwrap();
    assert_eq!((out.width(), out.height()), (2, 2));
    assert_eq!(bits(&out), vec![[0u32; 4]; 4]);
}

#[test]
fn straighten_centre_sample_and_corners_hand_computed_exact() {
    // 4x4 at 1 deg grows to 5x5, so dst centre = 2.5 and the destination pixel
    // (2, 2) has centre offset rx = ry = 0 exactly. Its source coordinate is
    // 0*cos + 0*sin + 2 - 0.5 = 1.5 on both axes, exactly, for any angle: an
    // equal-weight (0.25) bilinear of source pixels (1,1), (2,1), (1,2), (2,2).
    // The values are dyadic, so the premultiplied f64 sums are exact:
    //   premult r: 0.5*1 + 1.0*0.5 + 0.25*0.5 + 0.25*1 = 1.375 -> /4 = 0.34375
    //   premult g: 0.25 + 0.375 + 0.25 + 0      = 0.875 -> /4 = 0.21875
    //   premult b: 1.0 + 0 + 0.25 + 0.25        = 1.5   -> /4 = 0.375
    //   alpha:     1 + 0.5 + 0.5 + 1            = 3.0   -> /4 = 0.75
    // and the output is premultiplied / alpha.
    let mut px = vec![[0.9f32, 0.8, 0.7, 1.0]; 16];
    px[5] = [0.5, 0.25, 1.0, 1.0]; // (1, 1)
    px[6] = [1.0, 0.75, 0.0, 0.5]; // (2, 1)
    px[9] = [0.25, 0.5, 0.5, 0.5]; // (1, 2)
    px[10] = [0.25, 0.0, 0.25, 1.0]; // (2, 2)
    let out = geometry::straighten(&img(4, 4, px), 1.0).unwrap();
    assert_eq!((out.width(), out.height()), (5, 5));
    let want: Px = [
        (0.34375f64 / 0.75) as f32,
        (0.21875f64 / 0.75) as f32,
        0.5,
        0.75,
    ];
    assert_eq!(
        out.pixels()[2 * 5 + 2].map(f32::to_bits),
        want.map(f32::to_bits)
    );
    // Canvas corners map outside 0..=3 on at least one axis (hand-computed:
    // e.g. (0,0) -> sx = -2cos - 2sin + 1.5 = -0.53), so they are exactly clear.
    for (x, y) in [(0usize, 0usize), (4, 0), (0, 4), (4, 4)] {
        assert_eq!(
            out.pixels()[y * 5 + x].map(f32::to_bits),
            [0u32; 4],
            "({x},{y})"
        );
    }
}

// ---------------------------------------------------------------------------
// 2. Film grain: v1 and v2 draw the same noise field
// ---------------------------------------------------------------------------

/// Restatement of `ops::splitmix64` (ops.rs:1515-1520, `pub(crate)`). This is
/// the published SplitMix64 finaliser; restating it lets the test check the
/// stream itself rather than only comparing one kernel with another.
fn splitmix64(mut v: u64) -> u64 {
    v = v.wrapping_add(0x9e37_79b9_7f4a_7c15);
    v = (v ^ (v >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    v = (v ^ (v >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    v ^ (v >> 31)
}

/// The signed unit noise `2u - 1` for pixel `i`, as both kernels define it.
fn signed_unit(seed: u64, source_id: u64, i: usize) -> f32 {
    let r = splitmix64(seed ^ source_id ^ (i as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15));
    ((r >> 40) as f32) / 16_777_215.0 * 2.0 - 1.0
}

const GRAIN_W: u32 = 8;
const GRAIN_H: u32 = 8;
const GREY: u8 = 128;
const GRAIN_AMOUNT: f32 = 0.5;
const SEED: u64 = 0x6A09_E667_F3BC_C909;
const SRC: u64 = 0xF07E_11A6_0000_0001;

fn flat_grey_bytes() -> Vec<u8> {
    [GREY, GREY, GREY, 255].repeat((GRAIN_W * GRAIN_H) as usize)
}

fn v2_grain_deltas(seed: u64, source_id: u64) -> Vec<f32> {
    let mut image = LinearImage::from_srgb8(GRAIN_W, GRAIN_H, &flat_grey_bytes()).unwrap();
    let before = image.pixels().to_vec();
    effects::film_grain(&mut image, GRAIN_AMOUNT, seed, source_id).unwrap();
    image
        .pixels()
        .iter()
        .zip(&before)
        .map(|(a, b)| {
            // Monochrome: the same noise lands on every channel.
            assert_eq!(a[0].to_bits(), a[1].to_bits());
            assert_eq!(a[1].to_bits(), a[2].to_bits());
            a[0] - b[0]
        })
        .collect()
}

fn v1_grain_bytes(seed: u64, source_id: u64, amount: f32) -> Vec<u8> {
    let mut bytes = flat_grey_bytes();
    fotella_image::ops::film_grain(&mut bytes, GRAIN_W, GRAIN_H, amount, seed, source_id);
    bytes
}

/// Why the chosen relations are valid.
///
/// On a flat opaque grey image both kernels compute, per pixel i,
/// `noise_i = (2 u_i - 1) * amount * 0.12 * midtone` (effects.rs:404-411,
/// ops.rs:980-991) with `u_i` from the same SplitMix64 expression and the same
/// pixel numbering. `midtone` depends only on the pixel's luminance, which is
/// the same for every pixel of a flat image, so within ONE kernel the noise is
/// `k * (2 u_i - 1)` with one positive constant `k`. (`frac01` and `.clamp` agree
/// on finite input.) The two kernels' `k` may differ by an ulp because v1
/// decodes in f32 (ops.rs:1404) and `LinearImage` decodes via an f64 table
/// (linear.rs:148), so we do NOT compare amplitudes across kernels.
///
/// v2 output is `g + noise_i` (f32 add, monotone in noise). v1 output is
/// `linear_to_srgb(g' + noise_i)`: clamp, sRGB encode, round, all monotone
/// non-decreasing (ops.rs:1413-1421). So:
/// - v2 delta has the sign of `2u - 1` and is ordered like `2u - 1`;
/// - v1 bytes are a monotone non-decreasing function of `2u - 1`, and their
///   offset from the grey byte is 0 or has the sign of `2u - 1` (given the
///   round trip `linear_to_srgb(srgb_to_linear(128)) == 128`, checked below).
///
/// Those relations hold only if both kernels draw the same field.
#[test]
fn film_grain_v1_and_v2_draw_the_same_noise_field() {
    let n = (GRAIN_W * GRAIN_H) as usize;
    let s: Vec<f32> = (0..n).map(|i| signed_unit(SEED, SRC, i)).collect();
    let d = v2_grain_deltas(SEED, SRC);
    let v1 = v1_grain_bytes(SEED, SRC, GRAIN_AMOUNT);
    let (pixels, _) = v1.as_chunks::<4>();
    let b: Vec<u8> = pixels.iter().map(|p| p[0]).collect();
    for p in pixels {
        assert_eq!((p[0], p[0]), (p[1], p[2]), "v1 grain is monochrome");
        assert_eq!(p[3], 255, "v1 grain keeps alpha");
    }

    // Round trip of the grey byte through v1's own transfer: an amount so small
    // that `g' + noise == g'` in f32 must leave every byte at 128.
    assert_eq!(v1_grain_bytes(SEED, SRC, 1.0e-12), flat_grey_bytes());

    // v2 vs the restated stream: sign and order, plus a tolerant amplitude
    // check against the documented formula.
    let g = LinearImage::from_srgb8(1, 1, &[GREY, GREY, GREY, 255])
        .unwrap()
        .pixels()[0][0];
    let y = 0.2126f32 * g + 0.7152 * g + 0.0722 * g;
    let k = GRAIN_AMOUNT * 0.12 * (0.35 + 0.65 * (4.0 * y * (1.0 - y)).clamp(0.0, 1.0));
    for i in 0..n {
        assert!(
            (d[i] - s[i] * k).abs() <= 1.0e-6,
            "pixel {i}: v2 delta {} vs restated noise {}",
            d[i],
            s[i] * k
        );
        if s[i].abs() > 1.0e-4 {
            assert_eq!(d[i] > 0.0, s[i] > 0.0, "pixel {i}: v2 sign");
            assert_ne!(d[i], 0.0, "pixel {i}");
        }
    }
    for i in 0..n {
        for j in 0..n {
            if s[i] < s[j] {
                assert!(d[i] <= d[j], "v2 order inverts at {i},{j}");
                assert!(b[i] <= b[j], "v1 order inverts at {i},{j}");
            }
            if d[i] < d[j] {
                assert!(b[i] <= b[j], "v1 vs v2 order inverts at {i},{j}");
            }
        }
        if b[i] > GREY {
            assert!(s[i] > 0.0 && d[i] > 0.0, "pixel {i}: v1 up, field down");
        }
        if b[i] < GREY {
            assert!(s[i] < 0.0 && d[i] < 0.0, "pixel {i}: v1 down, field up");
        }
    }

    // Not vacuous: the field spans several byte levels on both sides of grey.
    let mut levels: Vec<u8> = b.clone();
    levels.sort_unstable();
    levels.dedup();
    assert!(levels.len() >= 8, "v1 grain spans only {levels:?}");
    assert!(b.iter().any(|&v| v > GREY) && b.iter().any(|&v| v < GREY));
}

#[test]
fn film_grain_field_changes_with_seed_and_source_id() {
    let base_d = v2_grain_deltas(SEED, SRC);
    let base_b = v1_grain_bytes(SEED, SRC, GRAIN_AMOUNT);
    for (seed, src, what) in [(SEED + 1, SRC, "seed"), (SEED, SRC + 1, "source_id")] {
        let d = v2_grain_deltas(seed, src);
        let changed = d
            .iter()
            .zip(&base_d)
            .filter(|(a, b)| a.to_bits() != b.to_bits())
            .count();
        assert!(changed > d.len() / 2, "v2 field barely changed with {what}");
        assert_ne!(v1_grain_bytes(seed, src, GRAIN_AMOUNT), base_b, "v1 {what}");
        // The restated stream also moved, so the change is the field itself.
        let s: Vec<f32> = (0..d.len()).map(|i| signed_unit(seed, src, i)).collect();
        for i in 0..d.len() {
            if s[i].abs() > 1.0e-4 {
                assert_eq!(d[i] > 0.0, s[i] > 0.0, "{what}: pixel {i}");
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 3. Alpha discipline
// ---------------------------------------------------------------------------

/// 4x3, alpha cycling 0, 0.5, 1, 128/255; RGB varied (one pixel above 1,
/// strong reds for red eye).
fn alpha_image() -> LinearImage {
    let rgb: [[f32; 3]; 12] = [
        [0.8, 0.05, 0.05],
        [0.2, 0.4, 0.6],
        [0.05, 0.1, 0.02],
        [0.9, 0.7, 0.3],
        [0.5, 0.5, 0.5],
        [1.4, 0.2, 0.1],
        [0.01, 0.02, 0.03],
        [0.3, 0.6, 0.1],
        [0.7, 0.3, 0.9],
        [0.15, 0.15, 0.15],
        [0.6, 0.05, 0.04],
        [0.25, 0.35, 0.45],
    ];
    let alphas = [0.0, 0.5, 1.0, 128.0 / 255.0];
    img(
        4,
        3,
        rgb.iter()
            .enumerate()
            .map(|(i, c)| [c[0], c[1], c[2], alphas[i % 4]])
            .collect(),
    )
}

type Kernel = Box<dyn Fn(&mut LinearImage) -> Result<(), LinearImageError>>;

fn k(f: impl Fn(&mut LinearImage) -> Result<(), LinearImageError> + 'static) -> Kernel {
    Box::new(f)
}

/// Every in-place non-text kernel in float/{tone,effects,composite} (plus the
/// `tone::exposure` re-export of `linear::exposure`) with non-identity params.
/// Enumerated from source `pub fn` lists on 2026-10-21:
/// tone.rs:53,78,97,122,145,164,186,203,224 (+ re-export line 15);
/// effects.rs:83,125,163,201,249,268,303,350,385,419; composite.rs:23.
fn in_place_kernels() -> Vec<(&'static str, Kernel)> {
    vec![
        ("levels", k(|i| tone::levels(i, 0.05, 0.9))),
        ("exposure", k(|i| tone::exposure(i, 0.7))),
        ("contrast", k(|i| tone::contrast(i, 1.3))),
        ("fill_light", k(|i| tone::fill_light(i, 0.4))),
        ("highlights", k(|i| tone::highlights(i, 0.5))),
        ("shadows", k(|i| tone::shadows(i, 0.5))),
        ("white_balance", k(|i| tone::white_balance(i, 30.0))),
        ("color_temperature", k(|i| tone::color_temperature(i, 0.4))),
        (
            "neutral_balance",
            k(|i| {
                tone::neutral_balance(
                    i,
                    NeutralBalance {
                        l: 1.1,
                        m: 0.95,
                        s: 0.8,
                    },
                )
            }),
        ),
        ("saturation", k(|i| tone::saturation(i, 1.5))),
        ("sharpen", k(|i| effects::sharpen(i, 0.8))),
        (
            "filtered_bw",
            k(|i| effects::filtered_bw(i, [220, 156, 86], 0.7)),
        ),
        (
            "focal_bw",
            k(|i| effects::focal_bw(i, 0.8, 0.1, 0.5, [0.5, 0.5])),
        ),
        (
            "graduated_tint",
            k(|i| effects::graduated_tint(i, [82, 138, 212], 0.6, 0.4, 0.5, 0.6)),
        ),
        ("sepia", k(|i| effects::sepia(i, 0.5))),
        ("tint", k(|i| effects::tint(i, [196, 92, 144], 0.4))),
        (
            "soft_focus",
            k(|i| effects::soft_focus(i, 0.8, 0.1, 0.5, [0.5, 0.5])),
        ),
        ("glow", k(|i| effects::glow(i, 0.6, 0.5))),
        ("film_grain", k(|i| effects::film_grain(i, 0.5, 7, 9))),
        (
            "red_eye",
            k(|i| effects::red_eye(i, 0.9, &[[0.0, 0.0, 1.0, 1.0]])),
        ),
        (
            "retouch_patch",
            k(|i| composite::retouch_patch(i, [1.5, 1.5], [2.5, 1.5], 1.5, 0.5, 1.0)),
        ),
    ]
}

#[test]
fn every_non_text_kernel_keeps_alpha_bit_identical() {
    let kernels = in_place_kernels();
    assert_eq!(kernels.len(), 21, "kernel inventory drifted");
    for (name, kernel) in kernels {
        let mut image = alpha_image();
        let (alpha_before, rgb_before) = (alpha_bits(&image), rgb_bits(&image));
        kernel(&mut image).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(alpha_bits(&image), alpha_before, "{name}: alpha changed");
        // Non-vacuous: the params really edited the image.
        assert_ne!(
            rgb_bits(&image),
            rgb_before,
            "{name}: no RGB change, test vacuous"
        );
        assert!(
            image
                .pixels()
                .iter()
                .all(|p| p.iter().all(|c| c.is_finite())),
            "{name}: non-finite output"
        );
    }
}

#[test]
fn rotate_moves_alpha_with_rgb_on_alpha_image() {
    // 4x3 source indices: 0 1 2 3 / 4 5 6 7 / 8 9 10 11. Hand-written targets.
    use geometry::QuarterTurn::*;
    let src = alpha_image();
    let p = src.pixels().to_vec();
    for (turn, (w, h), idx) in [
        (Cw90, (3, 4), [8, 4, 0, 9, 5, 1, 10, 6, 2, 11, 7, 3]),
        (Cw180, (4, 3), [11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0]),
        (Cw270, (3, 4), [3, 7, 11, 2, 6, 10, 1, 5, 9, 0, 4, 8]),
    ] {
        let out = geometry::rotate(&src, turn);
        assert_eq!((out.width(), out.height()), (w, h), "{turn:?}");
        let want: Vec<Px> = idx.iter().map(|&i| p[i]).collect();
        assert_eq!(bits(&out), bits_of(&want), "{turn:?}");
    }
    let out = geometry::crop(&src, 1, 0, 2, 3).unwrap();
    assert_eq!(bits(&out), bits_of(&[p[1], p[2], p[5], p[6], p[9], p[10]]));
}

#[test]
fn straighten_alpha_stays_in_unit_range() {
    // Straighten interpolates alpha, so "bit-identical" and "same permutation"
    // have no meaning for it (float/mod.rs:7-8 overclaims; geometry.rs:159-167
    // computes a new alpha). What it must keep is the LinearImage invariant.
    for deg in [3.0f32, -12.5, 30.0] {
        let out = geometry::straighten(&alpha_image(), deg).unwrap();
        for p in out.pixels() {
            assert!((0.0..=1.0).contains(&p[3]), "deg {deg}: alpha {}", p[3]);
            assert!(p.iter().all(|c| c.is_finite()));
        }
    }
}

#[test]
fn composite_text_never_lowers_alpha() {
    let mut image = alpha_image();
    let before = image.pixels().to_vec();
    // 4x3 layer laid exactly over the image (origin = anchor = 0, no turn), so
    // each destination pixel samples the mask at its own index. Mixed coverage.
    let fill: [u8; 12] = [255, 128, 0, 255, 64, 255, 255, 0, 200, 255, 32, 255];
    let outline: [u8; 12] = [255, 255, 255, 0, 255, 0, 128, 255, 0, 64, 255, 0];
    let layer = TextLayer {
        width: 4,
        height: 3,
        fill: &fill,
        outline: &outline,
        origin: [0.0, 0.0],
        anchor: [0.0, 0.0],
        rotation: 0.0,
        fill_argb: 0x80FF_2010,
        outline_argb: 0xC010_20F0,
    };
    composite::composite_text(&mut image, &layer);
    let mut raised = 0;
    for (i, (a, b)) in image.pixels().iter().zip(&before).enumerate() {
        assert!(a[3] >= b[3], "pixel {i}: alpha {} -> {}", b[3], a[3]);
        assert!((0.0..=1.0).contains(&a[3]));
        if a[3] > b[3] {
            raised += 1;
        }
    }
    // Non-vacuous: the alpha-0 pixel 0 is fully covered and must rise.
    assert!(image.pixels()[0][3] > 0.0);
    assert!(raised >= 3, "only {raised} pixels gained alpha");
}

// ---------------------------------------------------------------------------
// 4. Rejection leaves the image unchanged
// ---------------------------------------------------------------------------

const BAD: [f32; 3] = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY];

fn assert_rejected(
    kernel: &str,
    param: &str,
    f: &dyn Fn(&mut LinearImage, f32) -> Result<(), LinearImageError>,
) {
    for bad in BAD {
        let mut image = alpha_image();
        let before = bits(&image);
        match f(&mut image, bad) {
            Err(LinearImageError::NonFiniteParameter { name, value }) => {
                assert_eq!(name, param, "{kernel}({bad})");
                if bad.is_nan() {
                    assert!(value.is_nan(), "{kernel}.{param}: value {value}");
                } else {
                    assert_eq!(value, bad, "{kernel}.{param}");
                }
            }
            other => panic!("{kernel}.{param}={bad}: expected NonFiniteParameter, got {other:?}"),
        }
        assert_eq!(
            bits(&image),
            before,
            "{kernel}.{param}={bad}: image touched"
        );
    }
}

#[test]
fn every_kernel_rejects_every_non_finite_parameter_untouched() {
    type K<'a> = &'a dyn Fn(&mut LinearImage, f32) -> Result<(), LinearImageError>;
    // Bad value is substituted into one slot; every other param is non-identity
    // so a kernel that worked before validating would visibly edit the image.
    // An array literal (not vec!) so the `&closure` temporaries are extended.
    let cases: [(&str, &str, K<'_>); 47] = [
        ("levels", "black", &|i: &mut LinearImage, v: f32| {
            tone::levels(i, v, 0.9)
        }),
        ("levels", "white", &|i: &mut LinearImage, v: f32| {
            tone::levels(i, 0.05, v)
        }),
        ("exposure", "stops", &|i: &mut LinearImage, v: f32| {
            tone::exposure(i, v)
        }),
        ("contrast", "mult", &|i: &mut LinearImage, v: f32| {
            tone::contrast(i, v)
        }),
        ("fill_light", "amount", &|i: &mut LinearImage, v: f32| {
            tone::fill_light(i, v)
        }),
        ("highlights", "amount", &|i: &mut LinearImage, v: f32| {
            tone::highlights(i, v)
        }),
        ("shadows", "amount", &|i: &mut LinearImage, v: f32| {
            tone::shadows(i, v)
        }),
        ("white_balance", "shift", &|i: &mut LinearImage, v: f32| {
            tone::white_balance(i, v)
        }),
        (
            "color_temperature",
            "amount",
            &|i: &mut LinearImage, v: f32| tone::color_temperature(i, v),
        ),
        ("neutral_balance", "l", &|i: &mut LinearImage, v: f32| {
            tone::neutral_balance(
                i,
                NeutralBalance {
                    l: v,
                    m: 0.9,
                    s: 1.2,
                },
            )
        }),
        ("neutral_balance", "m", &|i: &mut LinearImage, v: f32| {
            tone::neutral_balance(
                i,
                NeutralBalance {
                    l: 1.1,
                    m: v,
                    s: 1.2,
                },
            )
        }),
        ("neutral_balance", "s", &|i: &mut LinearImage, v: f32| {
            tone::neutral_balance(
                i,
                NeutralBalance {
                    l: 1.1,
                    m: 0.9,
                    s: v,
                },
            )
        }),
        ("saturation", "mult", &|i: &mut LinearImage, v: f32| {
            tone::saturation(i, v)
        }),
        ("sharpen", "amount", &|i: &mut LinearImage, v: f32| {
            effects::sharpen(i, v)
        }),
        ("filtered_bw", "amount", &|i: &mut LinearImage, v: f32| {
            effects::filtered_bw(i, [220, 156, 86], v)
        }),
        ("focal_bw", "amount", &|i: &mut LinearImage, v: f32| {
            effects::focal_bw(i, v, 0.1, 0.5, [0.5, 0.5])
        }),
        ("focal_bw", "size", &|i: &mut LinearImage, v: f32| {
            effects::focal_bw(i, 0.8, v, 0.5, [0.5, 0.5])
        }),
        ("focal_bw", "sharpness", &|i: &mut LinearImage, v: f32| {
            effects::focal_bw(i, 0.8, 0.1, v, [0.5, 0.5])
        }),
        ("focal_bw", "centre_x", &|i: &mut LinearImage, v: f32| {
            effects::focal_bw(i, 0.8, 0.1, 0.5, [v, 0.5])
        }),
        ("focal_bw", "centre_y", &|i: &mut LinearImage, v: f32| {
            effects::focal_bw(i, 0.8, 0.1, 0.5, [0.5, v])
        }),
        (
            "graduated_tint",
            "amount",
            &|i: &mut LinearImage, v: f32| {
                effects::graduated_tint(i, [82, 138, 212], v, 0.4, 0.5, 0.6)
            },
        ),
        ("graduated_tint", "shade", &|i: &mut LinearImage, v: f32| {
            effects::graduated_tint(i, [82, 138, 212], 0.6, v, 0.5, 0.6)
        }),
        (
            "graduated_tint",
            "feather",
            &|i: &mut LinearImage, v: f32| {
                effects::graduated_tint(i, [82, 138, 212], 0.6, 0.4, v, 0.6)
            },
        ),
        ("graduated_tint", "split", &|i: &mut LinearImage, v: f32| {
            effects::graduated_tint(i, [82, 138, 212], 0.6, 0.4, 0.5, v)
        }),
        ("sepia", "amount", &|i: &mut LinearImage, v: f32| {
            effects::sepia(i, v)
        }),
        ("tint", "amount", &|i: &mut LinearImage, v: f32| {
            effects::tint(i, [196, 92, 144], v)
        }),
        ("soft_focus", "amount", &|i: &mut LinearImage, v: f32| {
            effects::soft_focus(i, v, 0.1, 0.5, [0.5, 0.5])
        }),
        ("soft_focus", "size", &|i: &mut LinearImage, v: f32| {
            effects::soft_focus(i, 0.8, v, 0.5, [0.5, 0.5])
        }),
        ("soft_focus", "sharpness", &|i: &mut LinearImage, v: f32| {
            effects::soft_focus(i, 0.8, 0.1, v, [0.5, 0.5])
        }),
        ("soft_focus", "centre_x", &|i: &mut LinearImage, v: f32| {
            effects::soft_focus(i, 0.8, 0.1, 0.5, [v, 0.5])
        }),
        ("soft_focus", "centre_y", &|i: &mut LinearImage, v: f32| {
            effects::soft_focus(i, 0.8, 0.1, 0.5, [0.5, v])
        }),
        ("glow", "intensity", &|i: &mut LinearImage, v: f32| {
            effects::glow(i, v, 0.5)
        }),
        ("glow", "radius", &|i: &mut LinearImage, v: f32| {
            effects::glow(i, 0.6, v)
        }),
        ("film_grain", "amount", &|i: &mut LinearImage, v: f32| {
            effects::film_grain(i, v, 7, 9)
        }),
        ("red_eye", "strength", &|i: &mut LinearImage, v: f32| {
            effects::red_eye(i, v, &[[0.0, 0.0, 1.0, 1.0]])
        }),
        ("red_eye", "regions", &|i: &mut LinearImage, v: f32| {
            effects::red_eye(i, 0.9, &[[v, 0.0, 1.0, 1.0]])
        }),
        ("red_eye", "regions", &|i: &mut LinearImage, v: f32| {
            effects::red_eye(i, 0.9, &[[0.0, v, 1.0, 1.0]])
        }),
        ("red_eye", "regions", &|i: &mut LinearImage, v: f32| {
            effects::red_eye(i, 0.9, &[[0.0, 0.0, v, 1.0]])
        }),
        ("red_eye", "regions", &|i: &mut LinearImage, v: f32| {
            effects::red_eye(i, 0.9, &[[0.0, 0.0, 1.0, v]])
        }),
        // A bad SECOND region: the first region is valid, so validation must
        // cover all regions before any pixel is touched.
        ("red_eye", "regions", &|i: &mut LinearImage, v: f32| {
            effects::red_eye(i, 0.9, &[[0.0, 0.0, 1.0, 1.0], [0.1, 0.1, v, 0.2]])
        }),
        (
            "retouch_patch",
            "target_x",
            &|i: &mut LinearImage, v: f32| {
                composite::retouch_patch(i, [v as f64, 1.5], [2.5, 1.5], 1.5, 0.5, 1.0)
            },
        ),
        (
            "retouch_patch",
            "target_y",
            &|i: &mut LinearImage, v: f32| {
                composite::retouch_patch(i, [1.5, v as f64], [2.5, 1.5], 1.5, 0.5, 1.0)
            },
        ),
        (
            "retouch_patch",
            "source_x",
            &|i: &mut LinearImage, v: f32| {
                composite::retouch_patch(i, [1.5, 1.5], [v as f64, 1.5], 1.5, 0.5, 1.0)
            },
        ),
        (
            "retouch_patch",
            "source_y",
            &|i: &mut LinearImage, v: f32| {
                composite::retouch_patch(i, [1.5, 1.5], [2.5, v as f64], 1.5, 0.5, 1.0)
            },
        ),
        ("retouch_patch", "radius", &|i: &mut LinearImage, v: f32| {
            composite::retouch_patch(i, [1.5, 1.5], [2.5, 1.5], v as f64, 0.5, 1.0)
        }),
        (
            "retouch_patch",
            "feather",
            &|i: &mut LinearImage, v: f32| {
                composite::retouch_patch(i, [1.5, 1.5], [2.5, 1.5], 1.5, v, 1.0)
            },
        ),
        (
            "retouch_patch",
            "opacity",
            &|i: &mut LinearImage, v: f32| {
                composite::retouch_patch(i, [1.5, 1.5], [2.5, 1.5], 1.5, 0.5, v)
            },
        ),
    ];
    for (kernel, param, f) in cases {
        assert_rejected(kernel, param, f);
    }
}

#[test]
fn straighten_rejects_non_finite_angle_input_untouched() {
    let src = alpha_image();
    let before = bits(&src);
    for bad in BAD {
        match geometry::straighten(&src, bad) {
            Err(LinearImageError::NonFiniteParameter { name, value }) => {
                assert_eq!(name, "deg");
                assert!(value.is_nan() == bad.is_nan() && (bad.is_nan() || value == bad));
            }
            other => panic!("straighten({bad}): {other:?}"),
        }
        assert_eq!(bits(&src), before);
    }
}

// ---------------------------------------------------------------------------
// 5. Version isolation through render()
// ---------------------------------------------------------------------------

/// 4x1 sRGB source for the contrast discriminator.
const CONTRAST_SRC: [u8; 16] = [
    200, 100, 30, 255, //
    128, 64, 0, 128, //
    255, 10, 180, 0, //
    50, 150, 250, 77,
];

#[test]
fn v1_record_renders_v1_byte_contrast_not_a_float_detour() {
    // v1 contrast (render.rs:737-746) at mult 1.5, hand-computed:
    // out = round(clamp(((v/255 - 0.5) * 1.5 + 0.5) * 255)) = round(1.5 v - 63.75)
    //   200 -> 236.25 -> 236   100 -> 86.25 -> 86   30 -> -18.75 -> 0
    //   128 -> 128.25 -> 128    64 -> 32.25 -> 32    0 -> 0
    //   255 -> 318.75 -> 255    10 -> 0             180 -> 206.25 -> 206
    //    50 -> 11.25 -> 11     150 -> 161.25 -> 161 250 -> 255
    // Alpha untouched.
    let want: [u8; 16] = [
        236, 86, 0, 255, //
        128, 32, 0, 128, //
        255, 0, 206, 0, //
        11, 161, 255, 77,
    ];
    let stack = EditStack::from_ops([Op::Contrast(1.5)]).unwrap();
    let out = render(&StackRecord::V1(stack.clone()), 4, 1, &CONTRAST_SRC, 3).unwrap();
    let Rendered::Byte {
        width,
        height,
        rgba,
    } = out.clone()
    else {
        panic!("v1 record must render Byte, got {out:?}");
    };
    assert_eq!((width, height), (4, 1));
    assert_eq!(rgba, want);
    assert_eq!(apply(&stack, 4, 1, &CONTRAST_SRC, 3), (4, 1, want.to_vec()));

    // The discriminator really discriminates: the v2 path on the same input
    // encodes to different bytes, so a float detour would have been caught.
    let mut float = LinearImage::from_srgb8(4, 1, &CONTRAST_SRC).unwrap();
    tone::contrast(&mut float, 1.5).unwrap();
    assert_ne!(float.to_srgb8(), want.to_vec());
}

#[test]
fn v2_record_renders_float_with_the_documented_contrast_formula() {
    let record = StackRecord::V2(FloatStack::from_ops([Op::Contrast(1.5)]).unwrap());
    let out = render(&record, 4, 1, &CONTRAST_SRC, 3).unwrap();
    let Rendered::Float(image) = out.clone() else {
        panic!("v2 record must render Float, got {out:?}");
    };
    // tone.rs:70-87: c' = (c - 0.18) * mult + 0.18 per channel, f32, no clamp;
    // alpha untouched. Restated here from the doc, not by calling the kernel.
    let decoded = LinearImage::from_srgb8(4, 1, &CONTRAST_SRC).unwrap();
    let want: Vec<Px> = decoded
        .pixels()
        .iter()
        .map(|p| {
            let f = |c: f32| (c - 0.18f32) * 1.5f32 + 0.18f32;
            [f(p[0]), f(p[1]), f(p[2]), p[3]]
        })
        .collect();
    assert_eq!(bits(&image), bits_of(&want));
    // Unclamped: the 0-byte channel goes negative, 255 goes above 1.
    assert!(image.pixels()[1][2] < 0.0);
    assert!(image.pixels()[2][0] > 1.0);
}

fn every_op() -> Vec<Op> {
    vec![
        Op::Rotate(Rotate::Cw90),
        Op::Flip(Flip { h: true, v: false }),
        Op::Crop(CropRect {
            x: 0.09375,
            y: 0.125,
            w: 0.8125,
            h: 0.75,
        }),
        Op::Straighten(4.25),
        Op::RedEye(RedEye::new(0.85, &[[0.64, 0.23, 0.14, 0.22]]).unwrap()),
        Op::Retouch(
            RetouchStack::from_patches(vec![Patch::new(
                [0.67, 0.65],
                [0.28, 0.65],
                0.075,
                0.55,
                0.9,
            )
            .unwrap()])
            .unwrap(),
        ),
        Op::Levels(Levels::new(0.07, 0.91).unwrap()),
        Op::Exposure(0.65),
        Op::Contrast(1.28),
        Op::FillLight(0.31),
        Op::Highlights(-0.24),
        Op::Shadows(0.27),
        Op::WhiteBalance(24.0),
        Op::ColorTemperature(-0.22),
        Op::NeutralBalance(neutral_balance_from_sample([176, 121, 84])),
        Op::Saturation(1.36),
        Op::Sharpen(0.82),
        Op::FilteredBw(FilteredBw::new([220, 156, 86], 0.74).unwrap()),
        Op::FocalBw(FocalBw::new(0.68, 0.28, 0.66, 0.43, 0.57).unwrap()),
        Op::GraduatedTint(GraduatedTint::new([82, 138, 212], 0.47, 0.38, 0.54, 0.46).unwrap()),
        Op::Sepia(0.43),
        Op::Warmify(0.57),
        Op::Tint(Tint::new([196, 92, 144], 0.36).unwrap()),
        Op::SoftFocus(SoftFocus::new(0.42, 0.31, 0.62, 0.56, 0.48).unwrap()),
        Op::Glow(Glow::new(0.38, 0.44).unwrap()),
        Op::FilmGrain(FilmGrain::new(0.34, 0x6A09_E667_F3BC_C909).unwrap()),
        Op::Invert(0.64),
        Op::Posterize(6),
        Op::Pixelate(0.03),
        Op::Vignette(Vignette::new(0.72, 0.33, [20, 10, 40]).unwrap()),
        Op::Border(Frame::new(0.04, 0.02, 0.0, [12, 34, 56], [210, 190, 170]).unwrap()),
        Op::Polaroid(Frame::new(0.05, 0.02, 0.0, [250, 245, 240], [40, 60, 80]).unwrap()),
        Op::DropShadow(Frame::new(0.08, 0.03, 45.0, [10, 10, 20], [240, 235, 230]).unwrap()),
        Op::MuseumMatte(Frame::new(0.07, 0.02, 0.0, [90, 60, 30], [230, 220, 200]).unwrap()),
        Op::Cinemascope(0.8),
        Op::Infrared(0.7),
        Op::HeatMap(0.6),
        Op::DuoTone(0.5),
        Op::PencilSketch(0.9),
        Op::Neon(0.8),
        Op::ComicBook(0.7),
        Op::Lomo(0.9),
        Op::Holga(0.8),
        Op::Hdr(0.7),
        Op::Orton(0.6),
        Op::Sixties(0.5),
        Op::CrossProcess(0.4),
        Op::Boost(0.9),
        Op::Soften(0.8),
        Op::FocalZoom(0.7),
        Op::Text(
            TextBox::new("v2", "Andale Mono")
                .and_then(|t| t.with_position(0.5, 0.5))
                .and_then(|t| t.with_size(20.0))
                .unwrap(),
        ),
    ]
}

#[test]
fn every_op_variant_renders_in_v2_without_not_in_render_version() {
    let ops = every_op();
    // Tracks OpKind::ALL, so a new Op variant breaks this test until listed.
    assert_eq!(ops.iter().map(Op::kind).collect::<Vec<_>>(), OpKind::ALL);
    let (w, h) = (32u32, 24u32);
    let rgba: Vec<u8> = (0..w * h * 4)
        .map(|i| {
            if i % 4 == 3 {
                255
            } else {
                (i * 37 % 251) as u8
            }
        })
        .collect();
    for op in &ops {
        let record = StackRecord::V2(FloatStack::from_ops([op.clone()]).unwrap());
        match render(&record, w, h, &rgba, 5) {
            Ok(Rendered::Float(_)) => {}
            Err(e @ EditError::NotInRenderVersion { .. }) => {
                panic!("{}: {e}", op.kind().key())
            }
            other => panic!("{}: unexpected {other:?}", op.kind().key()),
        }
        // And the same op as V1 never yields Float.
        let v1 = StackRecord::V1(EditStack::from_ops([op.clone()]).unwrap());
        assert!(
            matches!(render(&v1, w, h, &rgba, 5), Ok(Rendered::Byte { .. })),
            "{} v1",
            op.kind().key()
        );
    }
    let full = StackRecord::V2(FloatStack::from_ops(ops).unwrap());
    assert!(matches!(
        render(&full, w, h, &rgba, 5),
        Ok(Rendered::Float(_))
    ));
}
