//! Auto Contrast / Auto Colour analyse a ~1 MP sample (`analysis_sample`), not
//! the full decode. These tests pin that the sample gives the same answer.
//!
//! Tolerance, stated once for every full-versus-sampled comparison below:
//! auto_levels black and white encoded sRGB codes within 1 code value, and
//! auto_color Bradford gains l, m, s within 0.005. The one exception is the
//! deliberate straighten omission (the analysis path skips straighten), which
//! is measured separately at full resolution and bounded at 2 codes and 0.005
//! gains.

use fotella_edit::{
    analysis_sample, apply, auto_color, auto_levels, CropRect, EditStack, NeutralBalance, Op,
    Rotate,
};
use std::borrow::Cow;

const CODE_TOL: i32 = 1;
const GAIN_TOL: f32 = 0.005;

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as u32
    }
    /// Uniform noise in `-amp..=amp`.
    fn noise(&mut self, amp: i32) -> i32 {
        (self.next() % (2 * amp as u32 + 1)) as i32 - amp
    }
}

fn build(w: u32, h: u32, mut f: impl FnMut(u32, u32, &mut Lcg) -> [u8; 4]) -> Vec<u8> {
    let mut rng = Lcg(0x5EED);
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            out.extend_from_slice(&f(x, y, &mut rng));
        }
    }
    out
}

fn clamp8(v: i32) -> u8 {
    v.clamp(0, 249) as u8
}

/// Noisy diagonal gradient (codes about 40..190) with a warm cast.
fn gradient(w: u32, h: u32) -> Vec<u8> {
    build(w, h, |x, y, r| {
        let t = (x as f32 / w as f32 + y as f32 / h as f32) / 2.0;
        let v = 40 + (150.0 * t) as i32;
        [
            clamp8(v * 115 / 100 + r.noise(8)),
            clamp8(v + r.noise(8)),
            clamp8(v * 80 / 100 + r.noise(8)),
            255,
        ]
    })
}

/// Period-5 texture: every fifth column a dark, strongly warm tone, the rest a
/// bright, slightly warm tone, plus noise. 5 is the sampling stride for a
/// 24 MP photo. Auto Colour reads the brightest tenth of the pixels, so the
/// full image (and an unbiased sample) sees the bright columns, while a fixed
/// lattice at stride 5 sees only the dark columns and finds a different cast.
fn texture(w: u32, h: u32) -> Vec<u8> {
    build(w, h, |x, _y, r| {
        let [a, b, c] = if x % 5 == 0 {
            [90, 70, 50]
        } else {
            [200, 195, 180]
        };
        [
            clamp8(a + r.noise(6)),
            clamp8(b + r.noise(6)),
            clamp8(c + r.noise(6)),
            255,
        ]
    })
}

fn code(lin: f32) -> i32 {
    let e = if lin <= 0.003_130_8 {
        lin * 12.92
    } else {
        1.055 * lin.powf(1.0 / 2.4) - 0.055
    };
    (e * 255.0).round() as i32
}

fn levels_codes(px: &[u8]) -> Option<(i32, i32)> {
    auto_levels(px).map(|l| (code(l.black()), code(l.white())))
}

fn gains(px: &[u8]) -> Option<[f32; 3]> {
    auto_color(px).map(|b: NeutralBalance| [b.l, b.m, b.s])
}

/// Assert sampled analysis of `(w, h, px)` matches full-resolution analysis;
/// returns the printed numbers for the record.
fn check(name: &str, w: u32, h: u32, px: &[u8]) {
    let (sw, sh, small) = analysis_sample(w, h, px);
    assert!(
        (sw as u64 * sh as u64) < w as u64 * h as u64 / 4,
        "{name}: not subsampled"
    );
    let (fl, sl) = (
        levels_codes(px).expect("full levels"),
        levels_codes(&small).expect("sampled levels"),
    );
    let (fg, sg) = (
        gains(px).expect("full gains"),
        gains(&small).expect("sampled gains"),
    );
    let dg = (0..3).map(|i| (fg[i] - sg[i]).abs()).fold(0.0, f32::max);
    eprintln!(
        "{name}: {w}x{h} -> {sw}x{sh}; levels full {fl:?} sampled {sl:?}; gains full {fg:?} sampled {sg:?}; max gain dev {dg}"
    );
    assert!(
        (fl.0 - sl.0).abs() <= CODE_TOL,
        "{name}: black {fl:?} vs {sl:?}"
    );
    assert!(
        (fl.1 - sl.1).abs() <= CODE_TOL,
        "{name}: white {fl:?} vs {sl:?}"
    );
    assert!(dg <= GAIN_TOL, "{name}: gains {fg:?} vs {sg:?}");
}

#[test]
fn up_to_one_megapixel_is_returned_unchanged_so_analysis_is_bit_identical() {
    for (w, h) in [(1000, 1000), (640, 480), (3, 7)] {
        let px = gradient(w, h);
        let (sw, sh, s) = analysis_sample(w, h, &px);
        assert_eq!((sw, sh), (w, h));
        assert!(matches!(s, Cow::Borrowed(_)));
        assert_eq!(&*s, &px[..]);
        assert_eq!(auto_levels(&s), auto_levels(&px));
        assert_eq!(auto_color(&s), auto_color(&px));
    }
}

#[test]
fn sample_is_deterministic_and_sized_by_the_stride() {
    let px = gradient(1500, 1000); // 1.5 MP -> k = 2
    let (w, h, a) = analysis_sample(1500, 1000, &px);
    let (_, _, b) = analysis_sample(1500, 1000, &px);
    assert_eq!((w, h), (750, 500));
    assert_eq!(a, b);
    let (w, h, _) = analysis_sample(1501, 1001, &gradient(1501, 1001));
    assert_eq!((w, h), (751, 501));
}

#[test]
fn a_24mp_noisy_gradient_with_a_cast_matches_full_resolution() {
    let px = gradient(6000, 4000);
    check("gradient24", 6000, 4000, &px);
}

#[test]
fn a_texture_whose_period_divides_the_stride_matches_and_a_fixed_lattice_would_not() {
    let (w, h) = (6000u32, 4000u32);
    let px = texture(w, h);
    check("texture24", w, h, &px);

    // Naive fixed lattice at stride 5: every sample lands on x % 5 == 0.
    let k = 5usize;
    let mut naive = Vec::new();
    for y in (0..h as usize).step_by(k) {
        for x in (0..w as usize).step_by(k) {
            let i = (y * w as usize + x) * 4;
            naive.extend_from_slice(&px[i..i + 4]);
        }
    }
    let full = gains(&px).unwrap();
    let nv = gains(&naive);
    let dev = nv.map_or(f32::INFINITY, |n| {
        (0..3).map(|i| (full[i] - n[i]).abs()).fold(0.0, f32::max)
    });
    eprintln!("naive lattice gain deviation {dev} (jittered passes at {GAIN_TOL})");
    assert!(dev > GAIN_TOL * 10.0, "naive lattice unexpectedly fine");
}

fn geometry_stack() -> EditStack {
    let mut s = EditStack::new();
    s.set(Op::Rotate(Rotate::Cw90)).unwrap();
    s.set(Op::Crop(CropRect {
        x: 0.1,
        y: 0.15,
        w: 0.8,
        h: 0.7,
    }))
    .unwrap();
    s
}

/// Sampling error alone: rotate and crop on the full image, then analyse,
/// versus the sampled path (sample, rotate and crop, then analyse).
#[test]
fn full_resolution_rotate_crop_matches_the_sampled_rotate_crop_path() {
    let (w, h) = (4000u32, 3000u32);
    let px = gradient(w, h);
    let (_, _, full) = apply(&geometry_stack(), w, h, &px, 7);

    let (sw, sh, small) = analysis_sample(w, h, &px);
    let (_, _, fast) = apply(&geometry_stack(), sw, sh, &small, 7);
    let (fl, sl) = (levels_codes(&full).unwrap(), levels_codes(&fast).unwrap());
    let (fg, sg) = (gains(&full).unwrap(), gains(&fast).unwrap());
    let dg = (0..3).map(|i| (fg[i] - sg[i]).abs()).fold(0.0, f32::max);
    let dc = (fl.0 - sl.0).abs().max((fl.1 - sl.1).abs());
    eprintln!("sampling: levels full {fl:?} fast {sl:?}, code dev {dc}; gains full {fg:?} fast {sg:?}, gain dev {dg}");
    assert!(dc <= CODE_TOL);
    assert!(dg <= GAIN_TOL);
}

/// The deliberate straighten skip, not sampling error: both sides run at full
/// resolution, one with straighten(4 degrees) and one without. The analysis
/// path omits straighten, so this delta is what that omission costs.
#[test]
fn skipping_straighten_costs_at_most_two_codes_and_half_a_percent_gain() {
    const STRAIGHTEN_CODE_TOL: i32 = 2;
    let (w, h) = (4000u32, 3000u32);
    let px = gradient(w, h);
    let mut with = geometry_stack();
    with.set(Op::Straighten(4.0)).unwrap();
    let (_, _, a) = apply(&with, w, h, &px, 7);
    let (_, _, b) = apply(&geometry_stack(), w, h, &px, 7);
    let (al, bl) = (levels_codes(&a).unwrap(), levels_codes(&b).unwrap());
    let (ag, bg) = (gains(&a).unwrap(), gains(&b).unwrap());
    let dg = (0..3).map(|i| (ag[i] - bg[i]).abs()).fold(0.0, f32::max);
    let dc = (al.0 - bl.0).abs().max((al.1 - bl.1).abs());
    eprintln!("straighten omission: levels with {al:?} without {bl:?}, code dev {dc}; gains with {ag:?} without {bg:?}, gain dev {dg}");
    assert!(dc <= STRAIGHTEN_CODE_TOL);
    assert!(dg <= GAIN_TOL);
}

#[test]
fn a_large_transparent_region_is_still_excluded_after_sampling() {
    // 2400x3000 of content, versus the same content right-padded with 1600
    // columns of alpha-0 white garbage (4000x3000).
    let (cw, pw, h) = (2400u32, 4000u32, 3000u32);
    let content = gradient(cw, h);
    let mut padded = Vec::with_capacity((pw * h * 4) as usize);
    for y in 0..h as usize {
        padded.extend_from_slice(&content[y * cw as usize * 4..(y + 1) * cw as usize * 4]);
        padded.extend((0..(pw - cw)).flat_map(|_| [255, 255, 255, 0]));
    }
    let (_, _, a) = analysis_sample(cw, h, &content);
    let (_, _, b) = analysis_sample(pw, h, &padded);
    let (la, lb) = (levels_codes(&a).unwrap(), levels_codes(&b).unwrap());
    let (ga, gb) = (gains(&a).unwrap(), gains(&b).unwrap());
    let dg = (0..3).map(|i| (ga[i] - gb[i]).abs()).fold(0.0, f32::max);
    eprintln!("alpha0: levels {la:?} vs {lb:?}; gains {ga:?} vs {gb:?}; dev {dg}");
    assert!((la.0 - lb.0).abs() <= CODE_TOL && (la.1 - lb.1).abs() <= CODE_TOL);
    assert!(dg <= GAIN_TOL);
}
