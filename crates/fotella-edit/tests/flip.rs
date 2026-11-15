//! Flip horizontal and vertical: geometry that mirrors the turned photo. Real
//! pixels through the version 1 byte path, the version 2 float path and the
//! version 4 parity path, and real sidecar text.

use fotella_catalog::LosslessIni;
use fotella_edit::{
    apply, read_stack, render, write_stack, CropRect, EditStack, Flip, FloatStack, FrameMap, Op,
    OpKind, Patch, Rendered, RetouchStack, Rotate, StackRecord,
};
use fotella_image::LinearImage;

/// A 3 by 2 RGBA image whose six pixels all differ, alpha included.
fn asym() -> Vec<u8> {
    (0..6u8)
        .flat_map(|i| [10 * i + 1, 20 * i + 2, 30 * i + 3, 100 + i])
        .collect()
}

fn px(buf: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * w + x) * 4) as usize;
    [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
}

fn stack(ops: impl IntoIterator<Item = Op>) -> EditStack {
    EditStack::from_ops(ops).unwrap()
}

fn flip(h: bool, v: bool) -> Op {
    Op::Flip(Flip { h, v })
}

#[test]
fn flip_h_swaps_the_columns_exactly() {
    let src = asym();
    let (w, h, out) = apply(&stack([flip(true, false)]), 3, 2, &src, 0);
    assert_eq!((w, h), (3, 2));
    for y in 0..2 {
        for x in 0..3 {
            assert_eq!(px(&out, 3, x, y), px(&src, 3, 2 - x, y), "({x}, {y})");
        }
    }
    // The middle column stays, the outer two swap.
    assert_eq!(px(&out, 3, 0, 0), px(&src, 3, 2, 0));
    assert_eq!(px(&out, 3, 1, 1), px(&src, 3, 1, 1));
}

#[test]
fn flip_v_swaps_the_rows_exactly() {
    let src = asym();
    let (w, h, out) = apply(&stack([flip(false, true)]), 3, 2, &src, 0);
    assert_eq!((w, h), (3, 2));
    for y in 0..2 {
        for x in 0..3 {
            assert_eq!(px(&out, 3, x, y), px(&src, 3, x, 1 - y), "({x}, {y})");
        }
    }
}

#[test]
fn flip_h_twice_is_the_identity_and_a_toggled_stack_stores_nothing() {
    let src = asym();
    let once = stack([flip(true, false)]);
    let (_, _, a) = apply(&once, 3, 2, &src, 0);
    let (_, _, b) = apply(&once, 3, 2, &a, 0);
    assert_eq!(b, src);
    assert_ne!(a, src);
    // Setting the identity flip leaves no key behind.
    let mut s = once.clone();
    s.set(flip(false, false)).unwrap();
    assert!(s.get(OpKind::Flip).is_none());
    assert!(s.ops().is_empty());
}

#[test]
fn flip_h_and_v_equal_a_180_degree_rotate_exactly() {
    let src = asym();
    let (_, _, both) = apply(&stack([flip(true, true)]), 3, 2, &src, 0);
    let (_, _, turned) = apply(&stack([Op::Rotate(Rotate::Cw180)]), 3, 2, &src, 0);
    assert_eq!(both, turned);
    // The float path agrees: same pixels as the byte path.
    let record = StackRecord::V2(FloatStack::from_ops([flip(true, true)]).unwrap());
    let Rendered::Float(img) = render(&record, 3, 2, &src, 0).unwrap() else {
        panic!("a version 2 record renders float");
    };
    let want = LinearImage::from_srgb8(3, 2, &turned).unwrap();
    assert_eq!(img.pixels(), want.pixels());
}

#[test]
fn flip_after_a_rotate_mirrors_the_turned_frame() {
    // 3 by 2 turned 90 degrees clockwise is 2 by 3; Flip H then mirrors that.
    let src = asym();
    let (tw, th, turned) = apply(&stack([Op::Rotate(Rotate::Cw90)]), 3, 2, &src, 0);
    assert_eq!((tw, th), (2, 3));
    let (w, h, out) = apply(
        &stack([Op::Rotate(Rotate::Cw90), flip(true, false)]),
        3,
        2,
        &src,
        0,
    );
    assert_eq!((w, h), (2, 3));
    for y in 0..3 {
        for x in 0..2 {
            assert_eq!(px(&out, 2, x, y), px(&turned, 2, 1 - x, y));
        }
    }
}

#[test]
fn a_crop_set_after_a_flip_selects_the_expected_source_pixels() {
    // 4 by 2: pixel (x, y) carries x in red and y in green.
    let src: Vec<u8> = (0..2u8)
        .flat_map(|y| (0..4u8).flat_map(move |x| [x * 50, y * 100, 7, 255]))
        .collect();
    // After Flip H the displayed left half is the source right half, mirrored.
    // A crop of the displayed left half therefore holds source columns 3 and 2.
    let s = stack([
        flip(true, false),
        Op::Crop(CropRect {
            x: 0.0,
            y: 0.0,
            w: 0.5,
            h: 1.0,
        }),
    ]);
    let (w, h, out) = apply(&s, 4, 2, &src, 0);
    assert_eq!((w, h), (2, 2));
    for y in 0..2u32 {
        assert_eq!(px(&out, 2, 0, y), [150, y as u8 * 100, 7, 255]);
        assert_eq!(px(&out, 2, 1, y), [100, y as u8 * 100, 7, 255]);
    }
    // The float path (version 2) crops the same pixels.
    let record = StackRecord::V2(
        FloatStack::from_ops([
            flip(true, false),
            Op::Crop(CropRect {
                x: 0.0,
                y: 0.0,
                w: 0.5,
                h: 1.0,
            }),
        ])
        .unwrap(),
    );
    let Rendered::Float(img) = render(&record, 4, 2, &src, 0).unwrap() else {
        panic!("float");
    };
    let want = LinearImage::from_srgb8(2, 2, &out).unwrap();
    assert_eq!(img.pixels(), want.pixels());
}

/// A 64 by 32 grey photo with a 3 by 3 dark blemish centred on (48, 16).
fn blemished() -> Vec<u8> {
    let mut px = Vec::new();
    for y in 0..32u32 {
        for x in 0..64u32 {
            let dark = (47..=49).contains(&x) && (15..=17).contains(&y);
            let v = if dark { 20 } else { 120 };
            px.extend_from_slice(&[v, v, v, 255]);
        }
    }
    px
}

fn frac(x: f32, y: f32) -> [f32; 2] {
    [(x + 0.5) / 64.0, (y + 0.5) / 32.0]
}

#[test]
fn a_retouch_patch_still_lands_on_its_target_after_a_flip_in_v4() {
    let src = blemished();
    let patch = Patch::new(frac(48.0, 16.0), frac(56.0, 16.0), 0.1, 0.5, 1.0).unwrap();
    let retouch = Op::Retouch(RetouchStack::from_patches(vec![patch]).unwrap());
    for (h, v) in [(true, false), (false, true), (true, true)] {
        // V4 is the version 1 byte path with the parity flag.
        let with = stack([flip(h, v), retouch.clone()]).with_parity(true);
        let without = stack([flip(h, v)]).with_parity(true);
        // Where the blemish centre lands in the output.
        let (bx, by) = (if h { 63 - 48 } else { 48 }, if v { 31 - 16 } else { 16 });
        let (_, _, healed) = apply(&with, 64, 32, &src, 0);
        let (_, _, bare) = apply(&without, 64, 32, &src, 0);
        assert_eq!(px(&bare, 64, bx, by), [20, 20, 20, 255], "h={h} v={v}");
        for dy in -1i32..=1 {
            for dx in -1i32..=1 {
                let (x, y) = ((bx as i32 + dx) as u32, (by as i32 + dy) as u32);
                assert_eq!(
                    px(&healed, 64, x, y),
                    [120, 120, 120, 255],
                    "h={h} v={v} ({x}, {y})"
                );
            }
        }
        // And the frame map agrees on where the target is.
        let map = FrameMap::new(&with, 64, 32);
        let cur = map.to_current(patch.target());
        assert!(
            (cur[0] - (bx as f64 + 0.5)).abs() < 1e-6 && (cur[1] - (by as f64 + 0.5)).abs() < 1e-6
        );
        let back = map.to_original(cur);
        assert!((back[0] - patch.target()[0] as f64).abs() < 1e-6);
        assert!((back[1] - patch.target()[1] as f64).abs() < 1e-6);
    }
}

fn sidecar_text(stack: &EditStack) -> String {
    let mut ini = LosslessIni::parse("");
    write_stack(&mut ini, "a.jpg", stack);
    ini.to_string_lossless()
}

#[test]
fn flip_round_trips_through_the_sidecar_as_flipped_bits() {
    for (h, v, bits) in [(true, false, 1), (false, true, 2), (true, true, 3)] {
        let s = stack([flip(h, v)]);
        let text = sidecar_text(&s);
        assert!(
            text.lines().any(|l| l == format!("flip=flipped({bits})")),
            "{text}"
        );
        let back = read_stack(&LosslessIni::parse(&text), "a.jpg").unwrap();
        assert_eq!(back.get(OpKind::Flip), Some(flip(h, v)));
        assert_eq!(sidecar_text(&back), text, "byte-stable rewrite");
    }
    assert_eq!(
        Op::parse(OpKind::Flip, "flipped(0)").unwrap(),
        flip(false, false)
    );
    assert!(Op::parse(OpKind::Flip, "rotate(1)").is_err());
    assert!(Op::parse(OpKind::Flip, "flipped(x)").is_err());
}

#[test]
fn rotate_only_sidecars_are_unchanged_and_the_rotate_line_is_byte_identical() {
    let old = "[fotella.edit:a.jpg]\nrotate=rotate(1)\nexposure=0.5\n";
    let s = read_stack(&LosslessIni::parse(old), "a.jpg").unwrap();
    assert!(s.get(OpKind::Flip).is_none());
    assert_eq!(s.get(OpKind::Rotate), Some(Op::Rotate(Rotate::Cw90)));
    let rotate_only = sidecar_text(&stack([Op::Rotate(Rotate::Cw90)]));
    assert!(rotate_only.contains("rotate=rotate(1)\r\n"));
    assert!(!rotate_only.contains("flip"));
    // Adding a flip leaves the rotate line exactly as it was.
    let both = sidecar_text(&stack([Op::Rotate(Rotate::Cw90), flip(true, false)]));
    let lines: Vec<&str> = both.lines().collect();
    let r = lines.iter().position(|l| *l == "rotate=rotate(1)").unwrap();
    assert_eq!(lines[r + 1], "flip=flipped(1)", "flip follows rotate");
}

#[test]
fn flip_sits_between_rotate_and_crop_in_the_canonical_order() {
    let at = |k| OpKind::ALL.iter().position(|x| *x == k).unwrap();
    assert_eq!(at(OpKind::Flip), at(OpKind::Rotate) + 1);
    assert_eq!(at(OpKind::Crop), at(OpKind::Flip) + 1);
    assert_eq!(OpKind::from_key("flip"), Some(OpKind::Flip));
}
