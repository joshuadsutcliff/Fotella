//! Auto Contrast (levels), Auto Colour (grey-world neutral balance) and manual
//! red eye: no-ops, reference cases, determinism, bounds and banding.

use fotella_catalog::LosslessIni;
use fotella_edit::{
    apply, apply_band, auto_color, auto_levels, read_stack, write_stack, Band, CropRect, EditStack,
    Levels, NeutralBalance, Op, OpKind, RedEye, MAX_RED_EYE_REGIONS,
};

/// Linear light to sRGB-encoded 0..=1, for stating tolerances in code values.
fn lin(code: f32) -> f32 {
    let x = code / 255.0;
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

fn grey_px(v: u8) -> [u8; 4] {
    [v, v, v, 255]
}

fn flat(px: [u8; 4], count: usize) -> Vec<u8> {
    (0..count).flat_map(|_| px).collect()
}

/// A ramp of `n` opaque greys from `lo` to `hi`.
fn ramp(n: usize, lo: u8, hi: u8) -> Vec<u8> {
    (0..n)
        .flat_map(|i| {
            let v = lo as f32 + (hi - lo) as f32 * i as f32 / (n - 1) as f32;
            grey_px(v.round() as u8)
        })
        .collect()
}

fn set(op: Op) -> EditStack {
    let mut stack = EditStack::new();
    stack.set(op).unwrap();
    stack
}

fn roundtrip_sidecar(stack: &EditStack) -> EditStack {
    let mut ini = LosslessIni::parse("[encoding]\r\nutf8=1\r\n");
    write_stack(&mut ini, "basic.jpg", stack);
    let bytes = ini.to_string_lossless();
    read_stack(&LosslessIni::parse(&bytes), "basic.jpg").unwrap()
}

#[test]
fn crop_and_straighten_together_round_trip_the_sidecar_exactly() {
    let mut stack = EditStack::new();
    stack
        .set(Op::Crop(CropRect {
            x: 0.1234,
            y: 0.0567,
            w: 0.6543,
            h: 0.7001,
        }))
        .unwrap();
    stack.set(Op::Straighten(-4.2)).unwrap();
    stack
        .set(Op::Levels(Levels::new(0.05, 0.8).unwrap()))
        .unwrap();
    assert_eq!(roundtrip_sidecar(&stack), stack);
}

// ---------------------------------------------------------------- ordering

#[test]
fn red_eye_then_levels_sit_between_straighten_and_exposure() {
    let all = OpKind::ALL;
    // 25 since Retouch joined between red eye and levels, 26 with Warmify, 30
    // with Invert, Posterize, Pixelate and Vignette, 35 with the five frames, 41 with the six stylise effects, 50 with the nine looks.
    assert_eq!(all.len(), 51);
    let at = |k| all.iter().position(|x| *x == k).unwrap();
    assert_eq!(at(OpKind::RedEye), at(OpKind::Straighten) + 1);
    assert_eq!(at(OpKind::Retouch), at(OpKind::RedEye) + 1);
    assert_eq!(at(OpKind::Levels), at(OpKind::Retouch) + 1);
    assert_eq!(at(OpKind::Exposure), at(OpKind::Levels) + 1);
    assert_eq!(OpKind::from_key("redeye"), Some(OpKind::RedEye));
    assert_eq!(OpKind::from_key("levels"), Some(OpKind::Levels));
}

// ------------------------------------------------------------ auto contrast

#[test]
fn identity_levels_render_byte_exact_and_are_not_stored() {
    let src = ramp(64, 0, 255);
    let mut stack = EditStack::new();
    stack.set(Op::Levels(Levels::IDENTITY)).unwrap();
    assert!(stack.is_empty());
    let (_, _, out) = apply(&stack, 8, 8, &src, 0);
    assert_eq!(out, src);
}

#[test]
fn auto_levels_is_none_on_flat_grey_and_on_a_full_range_image() {
    assert!(auto_levels(&flat(grey_px(128), 400)).is_none());
    // 2% of the pixels sit at each extreme, beyond the 0.5% clip.
    let mut full = ramp(960, 60, 190);
    full.extend(flat(grey_px(0), 20));
    full.extend(flat(grey_px(255), 20));
    assert!(auto_levels(&full).is_none());
    assert!(auto_levels(&[]).is_none());
    // Fully transparent pixels are skipped, leaving nothing to analyse.
    assert!(auto_levels(&flat([90, 90, 90, 0], 100)).is_none());
}

#[test]
fn auto_levels_stretches_a_low_contrast_ramp_to_the_full_range() {
    // Tolerance: black/white within +-2 code values of the ramp ends after the
    // 0.5 percent clip (a few pixels in from each end of a 500-pixel ramp).
    let src = ramp(500, 60, 190);
    let levels = auto_levels(&src).expect("low contrast must be stretched");
    assert!(levels.black() >= lin(58.0) && levels.black() <= lin(62.0));
    assert!(levels.white() >= lin(187.0) && levels.white() <= lin(191.0));

    let (_, _, out) = apply(&set(Op::Levels(levels)), 25, 20, &src, 0);
    let min = out.chunks(4).map(|p| p[0]).min().unwrap();
    let max = out.chunks(4).map(|p| p[0]).max().unwrap();
    assert!(min <= 2, "darkest {min}");
    assert!(max >= 253, "brightest {max}");
    for (o, s) in out.chunks(4).zip(src.chunks(4)) {
        assert_eq!(o[0], o[1]);
        assert_eq!(o[1], o[2]);
        assert_eq!(o[3], s[3]);
    }
}

#[test]
fn one_hot_pixel_does_not_move_the_white_point() {
    let clean = ramp(500, 60, 190);
    let mut hot = clean.clone();
    hot.extend(grey_px(255));
    let a = auto_levels(&clean).unwrap();
    let b = auto_levels(&hot).unwrap();
    assert!(b.white() < lin(200.0), "white {}", b.white());
    assert!((a.white() - b.white()).abs() <= lin(192.0) - lin(188.0));
}

#[test]
fn auto_levels_skips_transparent_pixels() {
    let mut src = ramp(500, 60, 190);
    src.extend(flat([0, 0, 0, 0], 500));
    let levels = auto_levels(&src).unwrap();
    assert!(levels.black() >= lin(58.0));
}

#[test]
fn auto_levels_is_deterministic_and_survives_a_sidecar_reload() {
    let src = ramp(500, 60, 190);
    let first = auto_levels(&src).unwrap();
    assert_eq!(first, auto_levels(&src).unwrap());
    let stack = set(Op::Levels(first));
    let (_, _, a) = apply(&stack, 25, 20, &src, 9);
    let (_, _, b) = apply(&stack, 25, 20, &src, 9);
    assert_eq!(a, b);
    let reloaded = roundtrip_sidecar(&stack);
    assert_eq!(reloaded.get(OpKind::Levels), Some(Op::Levels(first)));
    let (_, _, c) = apply(&reloaded, 25, 20, &src, 9);
    assert_eq!(a, c);
}

#[test]
fn levels_rejects_bad_values_at_construction_and_parse() {
    assert!(Levels::new(0.1, 0.9).is_ok());
    for (b, w) in [
        (f32::NAN, 1.0),
        (0.0, f32::NAN),
        (f32::INFINITY, 1.0),
        (0.6, 0.4),
        (0.5, 0.5),
        (-0.1, 0.9),
        (0.0, 1.1),
        (0.5, 0.54),
    ] {
        assert!(Levels::new(b, w).is_err(), "({b}, {w})");
    }
    for text in [
        "levels(0.6,0.4)",
        "levels(0.5,0.54)",
        "levels(-0.1,0.9)",
        "levels(0,1.5)",
        "levels(NaN,1)",
        "levels(0.1)",
        "levels(0.1,0.5,0.9)",
        "levels(a,b)",
        "0.1,0.9",
        "",
    ] {
        assert!(Op::parse(OpKind::Levels, text).is_err(), "{text:?}");
    }
    let ok = Op::parse(OpKind::Levels, "levels(0.1,0.9)").unwrap();
    assert_eq!(
        ok.serialize_value(),
        "levels(0.1,0.9);color_model=linear-rec709"
    );
    assert!(Op::Levels(Levels::IDENTITY).is_identity());
}

#[test]
fn levels_in_row_bands_equals_apply() {
    let (w, h) = (7u32, 11u32);
    let src: Vec<u8> = (0..w * h)
        .flat_map(|i| {
            [
                (i * 3) as u8,
                (i * 5 + 10) as u8,
                (i * 7 + 40) as u8,
                200 + (i % 50) as u8,
            ]
        })
        .collect();
    let stack = set(Op::Levels(Levels::new(0.05, 0.8).unwrap()));
    let (_, _, expected) = apply(&stack, w, h, &src, 1);
    assert_ne!(expected, src);
    banded_matches(&stack, w, h, &src, &expected);
}

fn banded_matches(stack: &EditStack, w: u32, h: u32, src: &[u8], expected: &[u8]) {
    let row_len = (w * 4) as usize;
    for chunk_rows in [1u32, 2, 3, 4] {
        let mut banded = src.to_vec();
        for (i, chunk) in banded.chunks_mut(chunk_rows as usize * row_len).enumerate() {
            let rows = (chunk.len() / row_len) as u32;
            let band = Band {
                top: i as u32 * chunk_rows,
                full_height: h,
            };
            apply_band(stack, w, rows, chunk, 1, band);
        }
        assert_eq!(banded, expected, "chunks of {chunk_rows} rows");
    }
}

// -------------------------------------------------------------- auto colour

/// Grey patches multiplied by a linear-light cast.
fn cast_patches(cast: [f32; 3], greys: &[u8]) -> Vec<u8> {
    let enc = |v: f32| {
        let v = v.clamp(0.0, 1.0);
        let x = if v <= 0.003_130_8 {
            12.92 * v
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        };
        (x * 255.0).round() as u8
    };
    greys
        .iter()
        .flat_map(|&g| {
            let l = lin(g as f32);
            let px = [enc(l * cast[0]), enc(l * cast[1]), enc(l * cast[2]), 255];
            (0..100).flat_map(move |_| px)
        })
        .collect()
}

#[test]
fn auto_color_is_none_on_a_neutral_image() {
    let neutral: Vec<u8> = [60u8, 100, 140, 180, 220]
        .iter()
        .flat_map(|&g| flat(grey_px(g), 100))
        .collect();
    assert!(auto_color(&neutral).is_none());
    assert!(auto_color(&[]).is_none());
    // Only clipped, near-black and transparent pixels: nothing usable.
    let mut junk = flat([255, 200, 100, 255], 50);
    junk.extend(flat([3, 2, 1, 255], 50));
    junk.extend(flat([200, 90, 30, 0], 50));
    assert!(auto_color(&junk).is_none());
}

#[test]
fn auto_color_corrects_half_of_a_blue_cast_measured_in_the_highlights() {
    // Picasa-measured behaviour (round 2): Auto Colour reads the brightest
    // tenth of the pixels and corrects about half of their cast in log terms,
    // so it is a partial correction, not a full neutralisation. Here the
    // brightest patch (grey 190) carries a linear cast of R 0.8, B 1.25 against
    // G. After the stored balance, ln(R/G) and ln(B/G) of that patch, in linear
    // light, must be 0.4 to 0.6 of what they were (half, plus a margin for the
    // Bradford cross terms and 8-bit rounding).
    let src = cast_patches([0.8, 1.0, 1.25], &[70, 100, 130, 160, 190]);
    let balance = auto_color(&src).expect("a blue cast must be corrected");
    for g in [balance.l, balance.m, balance.s] {
        assert!((0.5..=2.0).contains(&g), "gain {g}");
    }
    let (_, _, out) = apply(&set(Op::NeutralBalance(balance)), 50, 10, &src, 0);
    let lin = |v: u8| {
        let e = v as f64 / 255.0;
        if e <= 0.040_45 {
            e / 12.92
        } else {
            ((e + 0.055) / 1.055).powf(2.4)
        }
    };
    // The last 100 pixels are the grey-190 patch.
    let log_ratios = |px: &[u8]| {
        let mut m = [0f64; 3];
        for p in px[px.len() - 400..].chunks(4) {
            for c in 0..3 {
                m[c] += lin(p[c]);
            }
        }
        [(m[0] / m[1]).ln(), (m[2] / m[1]).ln()]
    };
    let (before, after) = (log_ratios(&src), log_ratios(&out));
    for i in 0..2 {
        let kept = after[i] / before[i];
        assert!(
            (0.4..=0.6).contains(&kept),
            "channel {i}: log ratio {} -> {} keeps {kept}",
            before[i],
            after[i]
        );
    }
}

#[test]
fn a_balance_stored_by_the_earlier_grey_world_estimator_renders_as_before() {
    // Auto Colour stores concrete Bradford gains, so changing the estimator
    // does not touch old sidecars. This is the line the grey-world estimator
    // stored for test1.jpg (closeout G row 6b); it still parses to the same
    // gains and renders through the unchanged neutral-balance kernel.
    let op = Op::parse(OpKind::NeutralBalance, "balance(0.9789,1.0051,1.1263)").unwrap();
    let want = NeutralBalance {
        l: 0.9789,
        m: 1.0051,
        s: 1.1263,
    };
    assert_eq!(op, Op::NeutralBalance(want));
    let src = cast_patches([1.0, 1.0, 0.8], &[70, 100, 130, 160, 190]);
    let (_, _, out) = apply(&set(op), 50, 10, &src, 0);
    let mut direct = src.clone();
    fotella_image::neutral_balance(&mut direct, want);
    assert_eq!(out, direct);
}

#[test]
fn auto_color_clamps_gains_on_an_extreme_cast() {
    let src = cast_patches([0.0, 0.05, 1.0], &[150, 170, 190, 210]);
    let balance = auto_color(&src).expect("an extreme cast is still corrected");
    let gains = [balance.l, balance.m, balance.s];
    assert!(gains.iter().all(|g| (0.5..=2.0).contains(g)), "{gains:?}");
    assert!(
        gains.iter().any(|g| *g == 0.5 || *g == 2.0),
        "expected a clamped gain in {gains:?}"
    );
    assert!(Op::NeutralBalance(balance).validate().is_ok());
}

#[test]
fn auto_color_is_deterministic_and_survives_a_sidecar_reload() {
    let src = cast_patches([1.2, 1.0, 0.8], &[70, 100, 130, 160, 190]);
    let first = auto_color(&src).unwrap();
    assert_eq!(first, auto_color(&src).unwrap());
    let stack = set(Op::NeutralBalance(first));
    let (_, _, a) = apply(&stack, 50, 10, &src, 4);
    let (_, _, b) = apply(&stack, 50, 10, &src, 4);
    assert_eq!(a, b);
    let reloaded = roundtrip_sidecar(&stack);
    let (_, _, c) = apply(&reloaded, 50, 10, &src, 4);
    assert_eq!(a, c);
    assert_ne!(first, NeutralBalance::IDENTITY);
}

#[test]
fn auto_color_balance_rejects_bad_gains_and_bands_like_apply() {
    for gain in [0.24, 4.01, f32::NAN, f32::INFINITY] {
        let bad = NeutralBalance {
            l: 1.0,
            m: gain,
            s: 1.0,
        };
        assert!(Op::NeutralBalance(bad).validate().is_err(), "gain {gain}");
    }
    for text in [
        "balance(1,5,1)",
        "balance(1,0.1,1)",
        "balance(1,NaN,1)",
        "balance(1,1)",
        "balance(1,1,1,1)",
        "balance(a,1,1)",
    ] {
        assert!(Op::parse(OpKind::NeutralBalance, text).is_err(), "{text}");
    }

    let src = cast_patches([0.8, 1.0, 1.25], &[70, 100, 130, 160, 190]);
    let stack = set(Op::NeutralBalance(auto_color(&src).unwrap()));
    let (_, _, expected) = apply(&stack, 50, 10, &src, 1);
    assert_ne!(expected, src);
    banded_matches(&stack, 50, 10, &src, &expected);
}

// ----------------------------------------------------------------- red eye

const SKIN: [u8; 4] = [220, 170, 140, 255];
const REDDER_SKIN: [u8; 4] = [230, 150, 120, 255];
const PUPIL: [u8; 4] = [200, 30, 30, 255];
const SIDE: u32 = 40;

fn eye_image() -> Vec<u8> {
    let mut img = Vec::new();
    for y in 0..SIDE {
        for x in 0..SIDE {
            let in_disc = (x as f32 - 23.0).hypot(y as f32 - 20.0) <= 3.0;
            // Inside the region rect (10..30), left of x = 15 is redder skin.
            let px = if in_disc {
                PUPIL
            } else if (10..15).contains(&x) && (10..30).contains(&y) {
                REDDER_SKIN
            } else if x < 4 && y < 4 {
                PUPIL // a red pixel outside the region
            } else {
                SKIN
            };
            img.extend_from_slice(&px);
        }
    }
    img
}

fn eye_op() -> Op {
    Op::RedEye(RedEye::new(1.0, &[[0.25, 0.25, 0.5, 0.5]]).unwrap())
}

#[test]
fn identity_red_eye_renders_byte_exact() {
    let src = eye_image();
    for red in [
        RedEye::EMPTY,
        RedEye::new(0.0, &[[0.25, 0.25, 0.5, 0.5]]).unwrap(),
    ] {
        assert!(Op::RedEye(red).is_identity());
        let mut stack = EditStack::new();
        stack.set(Op::RedEye(red)).unwrap();
        assert!(stack.is_empty());
        let (_, _, out) = apply(&stack, SIDE, SIDE, &src, 0);
        assert_eq!(out, src);
    }
}

#[test]
fn red_eye_neutralises_the_pupil_and_leaves_everything_else_alone() {
    let src = eye_image();
    let (_, _, out) = apply(&set(eye_op()), SIDE, SIDE, &src, 0);
    let at = |buf: &[u8], x: u32, y: u32| {
        let i = ((y * SIDE + x) * 4) as usize;
        [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
    };
    // Pupil centre: red within 3 code values of (g + b) / 2 = 30.
    let c = at(&out, 23, 20);
    assert!(c[0].abs_diff(30) <= 3, "centre {c:?}");
    assert_eq!([c[1], c[2], c[3]], [30, 30, 255]);
    // Every pixel outside the pupil disc is byte-identical: both warm skins
    // inside the rect, plain skin, and the red pixel outside the region.
    for y in 0..SIDE {
        for x in 0..SIDE {
            if (x as f32 - 23.0).hypot(y as f32 - 20.0) <= 3.0 {
                continue;
            }
            assert_eq!(at(&out, x, y), at(&src, x, y), "pixel ({x},{y})");
        }
    }
    // Green, blue and alpha are untouched even inside the disc.
    for y in 0..SIDE {
        for x in 0..SIDE {
            let (o, s) = (at(&out, x, y), at(&src, x, y));
            assert_eq!([o[1], o[2], o[3]], [s[1], s[2], s[3]]);
        }
    }
}

#[test]
fn red_eye_is_deterministic_and_survives_a_sidecar_reload() {
    let src = eye_image();
    let stack = set(eye_op());
    let (_, _, a) = apply(&stack, SIDE, SIDE, &src, 2);
    let (_, _, b) = apply(&stack, SIDE, SIDE, &src, 2);
    assert_eq!(a, b);
    assert_ne!(a, src);
    let text = eye_op().serialize_value();
    assert_eq!(
        text,
        "redeye(1;0.25,0.25,0.5,0.5);color_model=linear-rec709"
    );
    let reloaded = roundtrip_sidecar(&stack);
    assert_eq!(reloaded.get(OpKind::RedEye), Some(eye_op()));
    let (_, _, c) = apply(&reloaded, SIDE, SIDE, &src, 2);
    assert_eq!(a, c);
}

#[test]
fn red_eye_rejects_bad_values_at_construction_and_parse() {
    let ok = [0.1, 0.1, 0.2, 0.2];
    assert!(RedEye::new(1.0, &[ok]).is_ok());
    assert!(RedEye::new(f32::NAN, &[ok]).is_err());
    assert!(RedEye::new(-0.1, &[ok]).is_err());
    assert!(RedEye::new(1.1, &[ok]).is_err());
    for region in [
        [0.9, 0.1, 0.2, 0.2],  // past the right edge
        [0.1, 0.9, 0.2, 0.2],  // past the bottom edge
        [0.1, 0.1, 0.0, 0.2],  // zero width
        [0.1, 0.1, 0.2, 0.0],  // zero height
        [-0.1, 0.1, 0.2, 0.2], // negative origin
        [f32::NAN, 0.1, 0.2, 0.2],
        [0.1, 0.1, f32::INFINITY, 0.2],
    ] {
        assert!(RedEye::new(1.0, &[region]).is_err(), "{region:?}");
    }
    let nine = vec![ok; MAX_RED_EYE_REGIONS + 1];
    assert!(RedEye::new(1.0, &nine).is_err());
    let mut full = RedEye::new(1.0, &nine[..MAX_RED_EYE_REGIONS]).unwrap();
    assert_eq!(full.regions().len(), MAX_RED_EYE_REGIONS);
    assert!(full.push_region(ok).is_err());
    assert!(full.with_region(ok).is_err());

    let nine_text = format!("redeye(1{})", ";0.1,0.1,0.2,0.2".repeat(9));
    let eight_text = format!("redeye(1{})", ";0.1,0.1,0.2,0.2".repeat(8));
    assert!(Op::parse(OpKind::RedEye, &eight_text).is_ok());
    for text in [
        nine_text.as_str(),
        "redeye(1;0.9,0.1,0.2,0.2)",
        "redeye(1;0.1,0.1,0,0.2)",
        "redeye(1;0.1,0.1,0.2)",
        "redeye(1;0.1,0.1,0.2,0.2,0.3)",
        "redeye(2;0.1,0.1,0.2,0.2)",
        "redeye(NaN;0.1,0.1,0.2,0.2)",
        "redeye(1;a,b,c,d)",
        "redeye(;0.1,0.1,0.2,0.2)",
        "redeye(1;)",
        "redeye(1;0.1,0.1,0.2,0.2;)",
        "redeye",
        "",
    ] {
        assert!(Op::parse(OpKind::RedEye, text).is_err(), "{text:?}");
    }
}

#[test]
fn red_eye_in_row_bands_equals_apply() {
    // A region that straddles band boundaries for every chunk size, plus a
    // second overlapping one.
    let src = eye_image();
    let red = RedEye::new(1.0, &[[0.25, 0.25, 0.5, 0.5], [0.5, 0.3, 0.3, 0.3]]).unwrap();
    let stack = set(Op::RedEye(red));
    let (_, _, expected) = apply(&stack, SIDE, SIDE, &src, 1);
    assert_ne!(expected, src);
    banded_matches(&stack, SIDE, SIDE, &src, &expected);
}
