//! The Retouch op: patch vectors in Fotella's own sidecar, rendered on demand
//! after geometry and red eye, placed through the original frame, and never
//! healed from pixels the geometry has cut away.

use fotella_catalog::LosslessIni;
use fotella_edit::{
    apply, read_stack, retouch_status, write_stack, Coverage, CropRect, EditStack, FrameMap, Op,
    OpKind, Patch, RedEye, RetouchStack, Rotate, Tint, MAX_RETOUCH_PATCHES,
};

/// A `w` by `h` opaque image whose pixel `(x, y)` is `f(x, y)`.
fn image(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 3]) -> Vec<u8> {
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let [r, g, b] = f(x, y);
            px.extend_from_slice(&[r, g, b, 255]);
        }
    }
    px
}

fn at(px: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * w + x) * 4) as usize;
    [px[i], px[i + 1], px[i + 2], px[i + 3]]
}

fn patch(target: [f32; 2], source: [f32; 2], radius: f32) -> Patch {
    Patch::new(target, source, radius, 0.5, 1.0).unwrap()
}

fn retouch(patches: &[Patch]) -> Op {
    // These tests pin the version 1 maths; version 2 is in retouch_v2.rs.
    Op::Retouch(
        RetouchStack::from_patches(patches.to_vec())
            .unwrap()
            .with_render_version(1)
            .unwrap(),
    )
}

fn stack(ops: impl IntoIterator<Item = Op>) -> EditStack {
    EditStack::from_ops(ops).unwrap()
}

fn srgb_to_linear(v: u8) -> f32 {
    let x = v as f32 / 255.0;
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(v: f32) -> u8 {
    let x = if v <= 0.003_130_8 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (x * 255.0).round().clamp(0.0, 255.0) as u8
}

/// Grey 120 everywhere but a 3 by 3 dark blemish centred on pixel (48, 16) of
/// a 64 by 32 photo.
fn blemished() -> (u32, u32, Vec<u8>) {
    let px = image(64, 32, |x, y| {
        if (47..=49).contains(&x) && (15..=17).contains(&y) {
            [20, 20, 20]
        } else {
            [120, 120, 120]
        }
    });
    (64, 32, px)
}

/// Original-frame fraction of pixel centre `(x, y)` on a 64 by 32 photo.
fn frac(x: f32, y: f32) -> [f32; 2] {
    [(x + 0.5) / 64.0, (y + 0.5) / 32.0]
}

// ---------------------------------------------------------- record and order

#[test]
fn retouch_record_round_trips_byte_exact() {
    let op = retouch(&[
        Patch::new([0.421, 0.33], [0.655, 0.34], 0.04, 0.5, 1.0).unwrap(),
        Patch::new([0.512, 0.28], [0.69, 0.3], 0.03, 0.6, 0.8).unwrap(),
    ]);
    let text = op.serialize_value();
    assert_eq!(
        text,
        "retouch(1;0.421,0.33,0.655,0.34,0.04,0.5,1;0.512,0.28,0.69,0.3,0.03,0.6,0.8)"
    );
    let back = Op::parse(OpKind::Retouch, &text).unwrap();
    assert_eq!(back, op);
    assert_eq!(back.serialize_value(), text);
    assert!(
        !text.contains("color_model"),
        "the render version, not a marker, carries the contract"
    );

    // Beside other ops, a legacy app key and a key Fotella does not model, a
    // whole sidecar parses and writes back byte for byte, and writing the
    // stack it reads back into it changes nothing.
    let mut stack = EditStack::new();
    stack.set(Op::Exposure(0.5)).unwrap();
    stack.set(op.clone()).unwrap();
    let mut ini = LosslessIni::parse("[a.jpg]\r\nstar=yes\r\n");
    write_stack(&mut ini, "a.jpg", &stack);
    let mut text = ini.to_string_lossless();
    text.push_str("[fotella.edit:b.jpg]\r\nfuturekey=keep me\r\n");
    let parsed = LosslessIni::parse(&text);
    assert_eq!(parsed.to_string_lossless(), text);
    let read = read_stack(&parsed, "a.jpg").unwrap();
    assert_eq!(read.get(OpKind::Retouch), Some(op));
    let mut again = parsed.clone();
    write_stack(&mut again, "a.jpg", &read);
    assert_eq!(again.to_string_lossless(), text);
}

#[test]
fn retouch_record_is_strict() {
    let good = "0.5,0.5,0.6,0.5,0.05,0.5,1";
    for bad in [
        format!("retouch(3;{good})"),
        format!("retouch({good})"),
        "retouch(1;0.5,0.5,0.6,0.5,0.05,0.5)".to_string(),
        "retouch(1;0.5,0.5,0.6,0.5,0.05,0.5,1,1)".to_string(),
        "retouch(1;0.5,0.5,0.6,0.5,0.05,0,1)".to_string(),
        "retouch(1;0.5,0.5,0.6,0.5,0.9,0.5,1)".to_string(),
        "retouch(1;2,0.5,0.6,0.5,0.05,0.5,1)".to_string(),
        "retouch(1;NaN,0.5,0.6,0.5,0.05,0.5,1)".to_string(),
        "retouch(1;0.5,0.5,0.6,0.5,0.05,0.5,1);color_model=linear-rec709".to_string(),
        format!(
            "retouch(1{})",
            format!(";{good}").repeat(MAX_RETOUCH_PATCHES + 1)
        ),
    ] {
        assert!(Op::parse(OpKind::Retouch, &bad).is_err(), "{bad}");
    }
    let full = format!(
        "retouch(1{})",
        format!(";{good}").repeat(MAX_RETOUCH_PATCHES)
    );
    assert!(Op::parse(OpKind::Retouch, &full).is_ok());
    // An empty list is the identity and is not stored.
    let empty = Op::parse(OpKind::Retouch, "retouch(1)").unwrap();
    assert!(empty.is_identity());
    let mut stack = EditStack::new();
    stack.set(empty).unwrap();
    assert!(stack.is_empty());
}

#[test]
fn retouch_order_is_after_redeye_before_levels() {
    let pos = |k| OpKind::ALL.iter().position(|x| *x == k).unwrap();
    assert_eq!(OpKind::ALL.len(), 51);
    assert_eq!(pos(OpKind::Retouch), pos(OpKind::RedEye) + 1);
    assert_eq!(pos(OpKind::Levels), pos(OpKind::Retouch) + 1);
    assert_eq!(pos(OpKind::Retouch), 5);
    assert_eq!(OpKind::from_key("retouch"), Some(OpKind::Retouch));
    assert_eq!(OpKind::Retouch.color_model(), None);
    assert_eq!(OpKind::Retouch.bounds(), None);
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "Retouch is a whole-buffer op")]
fn retouch_is_never_banded() {
    let (w, h, mut px) = blemished();
    let s = stack([retouch(&[patch(frac(48.0, 16.0), frac(56.0, 16.0), 0.1)])]);
    fotella_edit::apply_band(&s, w, h, &mut px, 0, fotella_edit::Band::whole(h));
}

#[test]
fn retouch_cap_is_enforced_in_the_model() {
    let p = patch([0.5, 0.5], [0.6, 0.5], 0.05);
    let mut list = RetouchStack::new();
    for _ in 0..MAX_RETOUCH_PATCHES {
        list.push(p).unwrap();
    }
    assert!(list.push(p).is_err());
    assert!(list.clone().with_patch(p).is_err());
    assert!(RetouchStack::from_patches(vec![p; MAX_RETOUCH_PATCHES + 1]).is_err());
    assert_eq!(list.len(), MAX_RETOUCH_PATCHES);
}

// ------------------------------------------------------------------- render

#[test]
fn retouch_heals_a_blemish_from_its_source() {
    let (w, h, px) = blemished();
    let s = stack([retouch(&[patch(frac(48.0, 16.0), frac(56.0, 16.0), 0.1)])]);
    let (_, _, out) = apply(&s, w, h, &px, 0);
    for y in 15..=17 {
        for x in 47..=49 {
            assert_eq!(at(&out, w, x, y), [120, 120, 120, 255], "({x}, {y})");
        }
    }
    assert_eq!(
        at(&px, w, 48, 16),
        [20, 20, 20, 255],
        "the input is untouched"
    );
}

#[test]
fn retouch_render_is_deterministic() {
    let px = image(48, 40, |x, y| {
        [(x * 5) as u8, (y * 6) as u8, ((x ^ y) * 9) as u8]
    });
    let s = stack([
        Op::Straighten(7.0),
        retouch(&[
            Patch::new([0.3, 0.4], [0.62, 0.55], 0.12, 0.7, 0.9).unwrap(),
            Patch::new([0.6, 0.5], [0.33, 0.41], 0.2, 0.3, 1.0).unwrap(),
            Patch::new([0.5, 0.5], [0.52, 0.47], 0.15, 1.0, 0.6).unwrap(),
        ]),
    ]);
    let first = apply(&s, 48, 40, &px, 0);
    for _ in 0..3 {
        assert_eq!(apply(&s, 48, 40, &px, 0), first);
    }
    assert_ne!(
        first.2,
        apply(&stack([Op::Straighten(7.0)]), 48, 40, &px, 0).2
    );
}

#[test]
fn retouch_neutral_is_a_byte_exact_no_op() {
    let px = image(32, 24, |x, y| [(x * 7) as u8, (y * 9) as u8, 200]);
    let (_, _, out) = apply(&EditStack::new(), 32, 24, &px, 0);
    assert_eq!(out, px);
    let zero = Patch::new([0.3, 0.3], [0.7, 0.6], 0.2, 0.5, 0.0).unwrap();
    let (_, _, out) = apply(&stack([retouch(&[zero])]), 32, 24, &px, 0);
    assert_eq!(out, px, "opacity 0 changes nothing");
    // A source equal to its target copies each pixel onto itself.
    let same = patch([0.5, 0.5], [0.5, 0.5], 0.2);
    let (_, _, out) = apply(&stack([retouch(&[same])]), 32, 24, &px, 0);
    assert_eq!(out, px, "a patch onto itself changes nothing");
}

#[test]
fn retouch_feather_zero_is_floored_not_a_black_disc() {
    // The model refuses a zero feather rather than clamping it.
    assert!(Patch::new([0.5, 0.5], [0.6, 0.5], 0.1, 0.0, 1.0).is_err());
    assert!(Patch::new([0.5, 0.5], [0.6, 0.5], 0.1, 0.019, 1.0).is_err());
    let hard = Patch::new([0.5, 0.5], [0.2, 0.5], 0.3, Patch::FEATHER_BOUNDS.min, 1.0).unwrap();
    assert_eq!(hard.feather(), 0.02);

    let px = image(
        40,
        40,
        |x, _| if x < 20 { [200, 60, 60] } else { [60, 60, 200] },
    );
    let (_, _, out) = apply(&stack([retouch(&[hard])]), 40, 40, &px, 0);
    for p in out.chunks(4) {
        assert!(p[0] >= 60 && p[2] >= 60, "no black pixel, got {p:?}");
    }
    // The centre of the disc is fully the source colour: a near-hard edge.
    assert_eq!(at(&out, 40, 20, 20), [200, 60, 60, 255]);

    // The kernel itself floors a zero feather, so even a raw call is finite.
    let mut raw = px.clone();
    fotella_image::retouch_patch(&mut raw, 40, 40, [30.0, 20.0], [8.0, 20.0], 6.0, 0.0, 1.0);
    for p in raw.chunks(4) {
        assert!(p[0] >= 60 && p[2] >= 60, "no black pixel, got {p:?}");
    }
    assert_eq!(at(&raw, 40, 30, 20), [200, 60, 60, 255]);
}

#[test]
fn retouch_samples_a_fractional_source_offset() {
    // A horizontal ramp, 10 levels a column. A source half a pixel right of
    // the target reads halfway between two columns, in linear light.
    let px = image(64, 16, |x, _| [(x * 3) as u8, (x * 3) as u8, (x * 3) as u8]);
    let map = FrameMap::new(&EditStack::new(), 64, 16);
    let target = [20.0f64, 8.0];
    let source = [40.5f64, 8.0];
    let p = Patch::new(
        [(target[0] / 64.0) as f32, (target[1] / 16.0) as f32],
        [(source[0] / 64.0) as f32, (source[1] / 16.0) as f32],
        map.radius_fraction(4.0),
        Patch::FEATHER_BOUNDS.min,
        1.0,
    )
    .unwrap();
    let (_, _, out) = apply(&stack([retouch(&[p])]), 64, 16, &px, 0);
    // Pixel (20, 7) has its centre at (20.5, 7.5) and reads the source at
    // (41.0, 7.5): exactly between columns 40 and 41.
    let (a, b) = (120u8, 123u8);
    let want = linear_to_srgb(0.5 * (srgb_to_linear(a) + srgb_to_linear(b)));
    let got = at(&out, 64, 20, 7)[0];
    assert!(got.abs_diff(want) <= 1, "got {got}, want {want}");
    assert!(got != a && got != b, "neither neighbour alone: {got}");
    // An integer offset would have copied column 40 or 41 outright.
}

#[test]
fn retouch_blends_in_linear_light() {
    // Black target, white source, half opacity: linear-light 0.5 encodes to
    // 188, where a byte lerp would give 128.
    let px = image(
        40,
        20,
        |x, _| if x < 20 { [0, 0, 0] } else { [255, 255, 255] },
    );
    let map = FrameMap::new(&EditStack::new(), 40, 20);
    let p = Patch::new(
        [10.0 / 40.0, 10.0 / 20.0],
        [30.0 / 40.0, 10.0 / 20.0],
        map.radius_fraction(5.0),
        Patch::FEATHER_BOUNDS.min,
        0.5,
    )
    .unwrap();
    let (_, _, out) = apply(&stack([retouch(&[p])]), 40, 20, &px, 0);
    let got = at(&out, 40, 10, 10)[0];
    assert_eq!(got, linear_to_srgb(0.5));
    assert!(
        got.abs_diff(188) <= 1 && got.abs_diff(128) > 40,
        "got {got}"
    );
}

#[test]
fn retouch_runs_before_tint_so_tint_covers_the_heal() {
    let (w, h, px) = blemished();
    let heal = retouch(&[patch(frac(48.0, 16.0), frac(56.0, 16.0), 0.1)]);
    let tint = Op::Tint(Tint::new([200, 60, 30], 0.8).unwrap());
    let (_, _, both) = apply(&stack([heal.clone(), tint.clone()]), w, h, &px, 0);
    // Tint over the healed photo, as two separate renders.
    let (_, _, healed) = apply(&stack([heal]), w, h, &px, 0);
    let (_, _, tinted_heal) = apply(&stack([tint.clone()]), w, h, &healed, 0);
    assert_eq!(both, tinted_heal, "the tint ran after the heal");
    // The healed spot carries the tint exactly as the clean grey around it.
    assert_eq!(at(&both, w, 48, 16), at(&both, w, 10, 10));
    let (_, _, tinted) = apply(&stack([tint]), w, h, &px, 0);
    assert_ne!(at(&both, w, 48, 16), at(&tinted, w, 48, 16));
}

#[test]
fn retouch_samples_after_red_eye() {
    // A red disc at the source is corrected by red eye before the patch
    // copies it, so the target receives the corrected pixels, not red ones.
    let px = image(64, 32, |x, y| {
        let (dx, dy) = (x as i32 - 50, y as i32 - 16);
        if dx * dx + dy * dy <= 9 {
            [220, 20, 20]
        } else {
            [120, 120, 120]
        }
    });
    let red = Op::RedEye(RedEye::new(1.0, &[[40.0 / 64.0, 8.0 / 32.0, 0.3, 0.5]]).unwrap());
    let heal = retouch(&[patch(frac(14.0, 16.0), frac(50.0, 16.0), 0.15)]);
    let (_, _, out) = apply(&stack([red.clone(), heal]), 64, 32, &px, 0);
    let (_, _, fixed) = apply(&stack([red]), 64, 32, &px, 0);
    let copied = at(&out, 64, 14, 16);
    assert_eq!(
        copied,
        at(&fixed, 64, 50, 16),
        "the corrected pixel was copied"
    );
    assert!(copied[0] < 150, "not the red source, got {copied:?}");
}

#[test]
fn retouch_later_patch_samples_earlier_ones_and_removal_resamples() {
    // Patch A paints a white spot onto the grey; patch B copies that spot on.
    let px = image(80, 20, |x, _| {
        if x >= 70 {
            [250, 250, 250]
        } else {
            [90, 90, 90]
        }
    });
    let a = patch([30.5 / 80.0, 10.5 / 20.0], [75.5 / 80.0, 10.5 / 20.0], 0.05);
    let b = patch([10.5 / 80.0, 10.5 / 20.0], [30.5 / 80.0, 10.5 / 20.0], 0.05);
    let (_, _, both) = apply(&stack([retouch(&[a, b])]), 80, 20, &px, 0);
    assert_eq!(at(&both, 80, 10, 10), [250, 250, 250, 255]);
    // Without A, B copies plain grey: removing a patch resamples its successors.
    let without = RetouchStack::from_patches(vec![a, b]).unwrap().without(0);
    let (_, _, only_b) = apply(&stack([Op::Retouch(without)]), 80, 20, &px, 0);
    assert_eq!(at(&only_b, 80, 10, 10), [90, 90, 90, 255]);
    // A patch whose discs overlap heals from its frozen source. Pixels are
    // written left to right and each reads two to its left, so pixel 42
    // would read the 38 already copied onto pixel 40 if nothing were frozen.
    let shift = patch([42.5 / 80.0, 10.5 / 20.0], [40.5 / 80.0, 10.5 / 20.0], 0.1);
    let ramp = image(80, 20, |x, _| [(x * 3) as u8, 0, 0]);
    let (_, _, out) = apply(&stack([retouch(&[shift])]), 80, 20, &ramp, 0);
    assert_eq!(at(&out, 80, 40, 10)[0], 38 * 3);
    assert_eq!(at(&out, 80, 42, 10)[0], 40 * 3, "read before written");
}

// --------------------------------------------------------------- geometry

#[test]
fn retouch_frame_map_tracks_a_pixel_through_rotate_crop_straighten() {
    let (w, h) = (40u32, 30u32);
    let (fx, fy) = (29u32, 7u32);
    let px = image(
        w,
        h,
        |x, y| if (x, y) == (fx, fy) { [255; 3] } else { [0; 3] },
    );
    let crop = CropRect {
        x: 0.1,
        y: 0.05,
        w: 0.8,
        h: 0.7,
    };
    let geometries = [
        vec![],
        vec![Op::Rotate(Rotate::Cw90)],
        vec![Op::Rotate(Rotate::Cw180)],
        vec![Op::Rotate(Rotate::Cw270)],
        vec![Op::Crop(crop)],
        vec![Op::Rotate(Rotate::Cw90), Op::Crop(crop)],
        vec![Op::Straighten(10.0)],
        vec![Op::Crop(crop), Op::Straighten(-12.0)],
        vec![
            Op::Rotate(Rotate::Cw270),
            Op::Crop(crop),
            Op::Straighten(7.0),
        ],
    ];
    let original = [(fx as f32 + 0.5) / w as f32, (fy as f32 + 0.5) / h as f32];
    for ops in geometries {
        let s = stack(ops.clone());
        let (cw, ch, out) = apply(&s, w, h, &px, 0);
        let map = FrameMap::new(&s, w, h);
        assert_eq!(map.current_size(), (cw, ch), "{ops:?}");
        let brightest = (0..cw * ch).max_by_key(|&i| out[(i * 4) as usize]).unwrap();
        let (bx, by) = (brightest % cw, brightest / cw);
        let [x, y] = map.to_current(original);
        assert!(
            (x - (bx as f64 + 0.5)).abs() <= 1.0 && (y - (by as f64 + 0.5)).abs() <= 1.0,
            "{ops:?}: mapped to ({x}, {y}), pixel is at ({bx}, {by})"
        );
        // And back again.
        let back = map.to_original([x, y]);
        assert!(
            (back[0] - original[0] as f64).abs() < 1e-6
                && (back[1] - original[1] as f64).abs() < 1e-6,
            "{ops:?}: {back:?}"
        );
    }
}

#[test]
fn retouch_coordinates_survive_a_later_crop() {
    let (w, h, px) = blemished();
    let p = patch(frac(48.0, 16.0), frac(56.0, 16.0), 0.1);
    let mut s = EditStack::new();
    s.set(retouch(&[p])).unwrap();
    let (_, _, out) = apply(&s, w, h, &px, 0);
    assert_eq!(at(&out, w, 48, 16), [120, 120, 120, 255]);

    // Crop to the right half after healing. The stored patch is unchanged and
    // the heal is still on the blemish, now at (16, 16) of the cropped photo.
    s.set(Op::Crop(CropRect {
        x: 0.5,
        y: 0.0,
        w: 0.5,
        h: 1.0,
    }))
    .unwrap();
    let (cw, ch, out) = apply(&s, w, h, &px, 0);
    assert_eq!((cw, ch), (32, 32));
    assert_eq!(s.get(OpKind::Retouch), Some(retouch(&[p])));
    for y in 15..=17 {
        for x in 15..=17 {
            assert_eq!(at(&out, cw, x, y), [120, 120, 120, 255], "({x}, {y})");
        }
    }
    // Rotating as well, with a crop of the turned frame that keeps the
    // blemish, still keeps the heal on it.
    s.set(Op::Rotate(Rotate::Cw90)).unwrap();
    s.set(Op::Crop(CropRect {
        x: 0.25,
        y: 0.0,
        w: 0.75,
        h: 1.0,
    }))
    .unwrap();
    let (cw, ch, out) = apply(&s, w, h, &px, 0);
    let unhealed = {
        let mut bare = s.clone();
        bare.clear(OpKind::Retouch);
        apply(&bare, w, h, &px, 0).2
    };
    let dark = |b: &[u8]| b.chunks(4).filter(|p| p[0] < 60).count();
    assert_eq!(dark(&unhealed), 9, "the blemish is in the rotated crop");
    assert_eq!(dark(&out), 0, "and the patch followed it ({cw}x{ch})");
}

#[test]
fn retouch_out_of_frame_and_unavailable_source() {
    // Grey 50 with a bright strip down the left edge.
    let (w, h) = (64u32, 32u32);
    let px = image(w, h, |x, _| if x < 8 { [250; 3] } else { [50; 3] });
    let map = FrameMap::new(&EditStack::new(), w, h);
    let r = map.radius_fraction(8.0);
    let hard = |t: [f32; 2], s: [f32; 2]| Patch::new(t, s, r, Patch::FEATHER_BOUNDS.min, 1.0);

    // Source straddling the left edge: only its in-frame half contributes.
    let straddle = hard([32.0 / 64.0, 0.5], [0.0, 0.5]).unwrap();
    let s = stack([retouch(&[straddle])]);
    let status = retouch_status(&s, w, h);
    assert_eq!(status[0].source, Coverage::Partial);
    assert_eq!(status[0].target, Coverage::Full);
    let (_, _, out) = apply(&s, w, h, &px, 0);
    assert_eq!(
        at(&out, w, 26, 16),
        [50, 50, 50, 255],
        "source off frame: unchanged"
    );
    assert_eq!(
        at(&out, w, 35, 16),
        [250, 250, 250, 255],
        "source in frame: healed"
    );

    // Target straddling the right edge: in-frame pixels are written, no panic.
    let edge = hard([1.0, 0.5], [0.0625, 0.5]).unwrap();
    let s = stack([retouch(&[edge])]);
    assert_eq!(retouch_status(&s, w, h)[0].target, Coverage::Partial);
    let (_, _, out) = apply(&s, w, h, &px, 0);
    assert_eq!(at(&out, w, 63, 16), [250, 250, 250, 255]);

    // Target wholly off the frame: flagged, nothing written.
    let gone = hard([1.4, 0.5], [0.3, 0.5]).unwrap();
    let s = stack([retouch(&[gone])]);
    let status = retouch_status(&s, w, h);
    assert_eq!(status[0].target, Coverage::None);
    assert!(!status[0].heals());
    assert_eq!(apply(&s, w, h, &px, 0).2, px);

    // A source a later crop discarded: flagged invalid, and the blemish is
    // left as it is rather than healed from the clamped edge.
    let (bw, bh, blem) = blemished();
    let p = patch(frac(48.0, 16.0), frac(60.0, 16.0), 0.1);
    let mut s = stack([retouch(&[p])]);
    s.set(Op::Crop(CropRect {
        x: 0.5,
        y: 0.0,
        w: 0.32,
        h: 1.0,
    }))
    .unwrap();
    let status = retouch_status(&s, bw, bh);
    assert_eq!(status[0].source, Coverage::None);
    assert_eq!(status[0].target, Coverage::Full);
    let (cw, _, out) = apply(&s, bw, bh, &blem, 0);
    assert_eq!(at(&out, cw, 16, 16), [20, 20, 20, 255], "not healed");
    let statuses = fotella_edit::apply_retouch(&s, bw, bh, &mut out.clone(), cw, 32);
    assert_eq!(statuses, status);
}

#[test]
fn retouch_source_over_transparent_corner_is_coverage_aware() {
    // No channel of the photo is below 100, so anything darker is bleed.
    let (w, h) = (40u32, 40u32);
    let px = image(w, h, |x, y| [100 + x as u8, 100 + y as u8, 128]);
    let base = stack([Op::Straighten(30.0)]);
    let map = FrameMap::new(&base, w, h);
    let (cw, ch) = map.current_size();
    // Target in the middle; source centred on the top-left corner, which the
    // straighten left transparent.
    let target = map.to_original([cw as f64 / 2.0, ch as f64 / 2.0]);
    let source = map.to_original([12.0, 12.0]);
    let p = Patch::new(
        [target[0] as f32, target[1] as f32],
        [source[0] as f32, source[1] as f32],
        map.radius_fraction(9.0),
        Patch::FEATHER_BOUNDS.min,
        1.0,
    )
    .unwrap();
    let mut s = base.clone();
    s.set(retouch(&[p])).unwrap();
    assert_eq!(retouch_status(&s, w, h)[0].source, Coverage::Partial);
    let (_, _, out) = apply(&s, w, h, &px, 0);
    let (_, _, plain) = apply(&base, w, h, &px, 0);
    assert_ne!(out, plain, "the patch healed from the photo it could see");
    let (tx, ty) = (cw / 2, ch / 2);
    for y in ty - 8..=ty + 8 {
        for x in tx - 8..=tx + 8 {
            let p = at(&out, cw, x, y);
            assert_eq!(p[3], 255, "destination alpha kept at ({x}, {y})");
            assert!(
                p[0] >= 100 && p[1] >= 100,
                "no black bleed at ({x}, {y}): {p:?}"
            );
        }
    }
    // A source wholly inside the corner heals nothing and says so.
    let corner = map.to_original([2.0, 2.0]);
    let q = Patch::new(
        [target[0] as f32, target[1] as f32],
        [corner[0] as f32, corner[1] as f32],
        map.radius_fraction(1.5),
        0.5,
        1.0,
    )
    .unwrap();
    let mut s = base.clone();
    s.set(retouch(&[q])).unwrap();
    assert_eq!(retouch_status(&s, w, h)[0].source, Coverage::None);
    assert_eq!(apply(&s, w, h, &px, 0).2, plain);
}

// ------------------------------------------------------------ undo and size

#[test]
fn retouch_undo_redo_one_patch() {
    let a = patch([0.2, 0.2], [0.4, 0.2], 0.05);
    let b = patch([0.7, 0.7], [0.5, 0.7], 0.05);
    let one = RetouchStack::new().with_patch(a).unwrap();
    let two = one.clone().with_patch(b).unwrap();
    let mut s = EditStack::new();
    s.set(Op::Retouch(one.clone())).unwrap();
    s.set(Op::Retouch(two.clone())).unwrap();
    assert_eq!(s.journal().len(), 2, "one entry per patch added");

    s.undo().unwrap();
    assert_eq!(s.get(OpKind::Retouch), Some(Op::Retouch(one.clone())));
    s.redo().unwrap();
    assert_eq!(s.get(OpKind::Retouch), Some(Op::Retouch(two.clone())));

    // The same after the sidecar is written and read back.
    let mut ini = LosslessIni::parse("");
    write_stack(&mut ini, "a.jpg", &s);
    let mut back = read_stack(&LosslessIni::parse(&ini.to_string_lossless()), "a.jpg").unwrap();
    assert_eq!(back, s);
    back.undo().unwrap();
    assert_eq!(back.get(OpKind::Retouch), Some(Op::Retouch(one)));
    let mut ini = LosslessIni::parse("");
    write_stack(&mut ini, "a.jpg", &back);
    let mut again = read_stack(&LosslessIni::parse(&ini.to_string_lossless()), "a.jpg").unwrap();
    again.redo().unwrap();
    assert_eq!(again.get(OpKind::Retouch), Some(Op::Retouch(two.clone())));

    // Removing a middle patch is one step, and one undo brings it back.
    let c = patch([0.5, 0.2], [0.5, 0.4], 0.05);
    let three = two.clone().with_patch(c).unwrap();
    again.set(Op::Retouch(three.clone())).unwrap();
    again.set(Op::Retouch(three.clone().without(1))).unwrap();
    assert_eq!(
        again.get(OpKind::Retouch),
        Some(Op::Retouch(RetouchStack::from_patches(vec![a, c]).unwrap()))
    );
    again.undo().unwrap();
    assert_eq!(again.get(OpKind::Retouch), Some(Op::Retouch(three)));
}

/// The sidecar bytes of a photo after `MAX_RETOUCH_PATCHES` single adds,
/// with every field rounded to `decimals` places.
fn full_history_bytes(decimals: i32) -> usize {
    let round = |v: f32| {
        let k = 10f32.powi(decimals);
        (v * k).round() / k
    };
    let mut s = EditStack::new();
    let mut list = RetouchStack::new();
    for i in 0..MAX_RETOUCH_PATCHES {
        let f = i as f32 / 97.0;
        let p = Patch::new(
            [round(0.123_456_7 + f * 0.5), round(0.765_432_1 - f * 0.5)],
            [round(0.234_567_8 + f * 0.4), round(0.654_321 - f * 0.4)],
            round(0.012_345_6 + f * 0.01),
            round(0.543_21),
            round(0.987_654),
        )
        .unwrap();
        list.push(p).unwrap();
        s.set(Op::Retouch(list.clone())).unwrap();
    }
    assert!(list.push(list.patches()[0]).is_err());
    let mut ini = LosslessIni::parse("");
    write_stack(&mut ini, "a.jpg", &s);
    let text = ini.to_string_lossless();
    let back = read_stack(&LosslessIni::parse(&text), "a.jpg").unwrap();
    assert_eq!(back, s);
    text.len()
}

#[test]
fn retouch_journal_cost_is_bounded() {
    // The edit screen stores positions and radius to 4 places (1/10000 of
    // the frame) and feather and opacity to 2, the accepted ceiling.
    // Measured at 203,819 bytes on 2026-10-20; the bound leaves room for the
    // writer's framing to change without hiding quadratic growth.
    let ui = full_history_bytes(4);
    assert!(ui < 224 * 1024, "a full retouch history is {ui} bytes");
    // Full f32 precision, which the model also accepts, is the worst case.
    let worst = full_history_bytes(9);
    assert!(worst < 320 * 1024, "worst case {worst} bytes");
    eprintln!("64-patch history: {ui} bytes as stored by the UI, {worst} at full precision");
}
