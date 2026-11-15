//! Effects tab 5, frames: Border, Polaroid, Drop Shadow, Museum Matte and
//! Cinemascope.
//!
//! Real pixels throughout: each frame is drawn over gradients and the Picasa
//! fixture and read back at the positions the layout puts its parts, the
//! sidecar is written and read back, and the tiled renderer is compared with
//! the contiguous one. Every frame keeps the photo's size. Parity with Picasa
//! is unverified: no Picasa pixel reference exists for these five.

#[path = "support/picasa_parity.rs"]
mod picasa_parity;

use fotella_catalog::LosslessIni;
use fotella_core::MemoryGovernor;
use fotella_edit::{
    apply, apply_band, read_record, render_linear_diagnostic, render_tiled, write_record, Band,
    EditStack, FloatStack, Frame, Op, OpKind, RenderVersion, StackRecord, TileGeometry, Vignette,
};
use fotella_image::tiled::TiledImage;
use fotella_image::LinearImage;
use picasa_parity::{load_fixture, render_at};

fn stack(op: Op) -> EditStack {
    EditStack::from_ops([op]).unwrap().with_parity(true)
}

/// The five frame ops at their tile defaults.
fn tiles() -> [(&'static str, Op); 5] {
    [
        ("border", Op::Border(Frame::BORDER)),
        ("polaroid", Op::Polaroid(Frame::POLAROID)),
        ("dropshadow", Op::DropShadow(Frame::DROP_SHADOW)),
        ("museummatte", Op::MuseumMatte(Frame::MUSEUM_MATTE)),
        ("cinemascope", Op::Cinemascope(1.0)),
    ]
}

/// A smooth gradient: red grows with the column, green with the row, blue is
/// constant 128. A bilinear sample of it is exact, and no frame colour used
/// below has blue 128.
fn gradient(w: u32, h: u32) -> Vec<u8> {
    let mut rgba = Vec::new();
    for y in 0..h {
        for x in 0..w {
            rgba.extend_from_slice(&[
                (f64::from(x) * 255.0 / f64::from(w - 1)).round() as u8,
                (f64::from(y) * 255.0 / f64::from(h - 1)).round() as u8,
                128,
                255,
            ]);
        }
    }
    rgba
}

/// A busy source, so a vacuous comparison cannot pass.
fn noisy(w: u32, h: u32) -> Vec<u8> {
    (0..w * h)
        .flat_map(|i| {
            let n = i.wrapping_mul(2_654_435_761);
            [(n >> 8) as u8, (n >> 16) as u8, (n >> 24) as u8, 255]
        })
        .collect()
}

fn px(img: &[u8], w: u32, x: u32, y: u32) -> [u8; 3] {
    let o = ((y * w + x) * 4) as usize;
    [img[o], img[o + 1], img[o + 2]]
}

#[test]
fn every_frame_keeps_the_size_in_every_render_version() {
    for (w, h) in [(256u32, 192u32), (101, 77), (77, 101), (400, 100)] {
        let src = noisy(w, h);
        for (name, op) in tiles() {
            let (ow, oh, out) = apply(&stack(op.clone()), w, h, &src, 1);
            assert_eq!((ow, oh), (w, h), "{name} {w}x{h} (version 4)");
            assert_eq!(out.len(), src.len());
            let (fw, fh, out5) = render_at(RenderVersion::V5, &[op], w, h, &src);
            assert_eq!((fw, fh), (w, h), "{name} {w}x{h} (version 5)");
            assert_eq!(out5.len(), src.len());
        }
    }
}

#[test]
fn border_draws_the_outer_band_then_the_inner_band_and_keeps_the_centre() {
    let (w, h) = (200u32, 150u32);
    let src = noisy(w, h);
    let (outer, inner) = ([10u8, 20, 30], [200u8, 100, 50]);
    // 0.05 and 0.03 of the long side (200): bands of 10 and 6 pixels.
    let frame = Frame::new(0.05, 0.03, 0.0, outer, inner).unwrap();
    let (_, _, out) = apply(&stack(Op::Border(frame)), w, h, &src, 1);
    let (mut n_outer, mut n_inner, mut n_centre) = (0, 0, 0);
    for y in 0..h {
        for x in 0..w {
            let d = x.min(y).min(w - 1 - x).min(h - 1 - y);
            let got = px(&out, w, x, y);
            if d < 10 {
                assert_eq!(got, outer, "outer band at ({x},{y})");
                n_outer += 1;
            } else if d < 16 {
                assert_eq!(got, inner, "inner band at ({x},{y})");
                n_inner += 1;
            } else {
                assert_eq!(got, px(&src, w, x, y), "centre at ({x},{y})");
                n_centre += 1;
            }
            assert_eq!(out[((y * w + x) * 4 + 3) as usize], 255);
        }
    }
    // The bands are rings of the right area: 200x150 minus 180x130, then minus 168x118.
    assert_eq!(n_outer, 200 * 150 - 180 * 130);
    assert_eq!(n_inner, 180 * 130 - 168 * 118);
    assert_eq!(n_centre, 168 * 118);
    // The tile default: 0.02 and 0.005 of the long side, black outside white.
    let (_, _, out) = apply(&stack(Op::Border(Frame::BORDER)), w, h, &src, 1);
    assert_eq!(px(&out, w, 0, 0), [0, 0, 0]);
    assert_eq!(px(&out, w, 3, 100), [0, 0, 0]);
    assert_eq!(px(&out, w, 4, 100), [255, 255, 255]);
    assert_eq!(px(&out, w, 5, 100), px(&src, w, 5, 100));
    // Both widths at zero is the identity.
    let none = Frame::new(0.0, 0.0, 0.0, outer, inner).unwrap();
    assert!(Op::Border(none).is_identity());
    assert!(!Op::Border(Frame::BORDER).is_identity());
}

#[test]
fn border_widths_scale_with_the_resolution() {
    let thickness = |w: u32, h: u32| {
        let src = gradient(w, h);
        let (_, _, out) = apply(&stack(Op::Border(Frame::BORDER)), w, h, &src, 1);
        (0..w / 2)
            .take_while(|&x| px(&out, w, x, h / 2) == [0, 0, 0])
            .count() as i64
    };
    let (small, large) = (thickness(400, 300), thickness(800, 600));
    assert_eq!((small, large), (8, 16));
}

#[test]
fn cinemascope_draws_black_bars_to_2_35_and_keeps_the_middle() {
    for (w, h, bar) in [(376u32, 282u32, 61u32), (400, 300, 65)] {
        let src = noisy(w, h);
        let (_, _, out) = apply(&stack(Op::Cinemascope(1.0)), w, h, &src, 1);
        let visible = h - 2 * bar;
        // The picture left between the bars is 2.35:1 to within a pixel.
        assert!(
            (f64::from(w) / f64::from(visible) - 2.35).abs() < 0.02,
            "{w}x{h}: visible {w}x{visible}"
        );
        for y in 0..h {
            for x in 0..w {
                let got = px(&out, w, x, y);
                if y < bar || y >= h - bar {
                    assert_eq!(got, [0, 0, 0], "bar at ({x},{y}) of {w}x{h}");
                } else {
                    assert_eq!(got, px(&src, w, x, y), "middle at ({x},{y}) of {w}x{h}");
                }
            }
        }
    }
    // Half strength draws half the bars; a photo wider than 2.35:1 gets none.
    let (w, h) = (376u32, 282u32);
    let src = noisy(w, h);
    let (_, _, half) = apply(&stack(Op::Cinemascope(0.5)), w, h, &src, 1);
    assert_eq!(px(&half, w, 5, 30), [0, 0, 0]);
    assert_eq!(px(&half, w, 5, 31), px(&src, w, 5, 31));
    let wide = noisy(480, 160);
    let (_, _, out) = apply(&stack(Op::Cinemascope(1.0)), 480, 160, &wide, 1);
    assert_eq!(out, wide);
    assert!(Op::Cinemascope(0.0).is_identity() && !Op::Cinemascope(1.0).is_identity());
}

/// The longest run of `colour` going down column `x` from row `from`.
fn run_down(img: &[u8], w: u32, h: u32, x: u32, from: u32, colour: [u8; 3]) -> u32 {
    (from..h)
        .take_while(|&y| px(img, w, x, y) == colour)
        .count() as u32
}

#[test]
fn polaroid_has_a_card_with_a_thicker_bottom_and_shows_the_photo() {
    let (w, h) = (240u32, 180u32);
    let src = gradient(w, h);
    let op = Op::Polaroid(Frame::POLAROID);
    let (_, _, out) = apply(&stack(op.clone()), w, h, &src, 1);
    let layout = op.frame_layout(w, h).unwrap();
    let [left, top, right, bottom] = layout.photo_rect().map(|v| v as u32);
    let (card, back) = ([255u8, 255, 255], [226u8, 226, 226]);
    let mid = w / 2;
    // Down the middle column: background, the card's top margin, the photo,
    // the card's bottom margin, background.
    let margin_top = run_down(&out, w, h, mid, 0, back);
    let side_top = run_down(&out, w, h, mid, margin_top, card);
    assert_eq!(
        margin_top + side_top,
        top,
        "the photo starts after the card's top"
    );
    let side_bottom = run_down(&out, w, h, mid, bottom, card);
    let margin_bottom = run_down(&out, w, h, mid, bottom + side_bottom, back);
    assert_eq!(
        bottom + side_bottom + margin_bottom,
        h,
        "{margin_bottom} of background below"
    );
    assert_eq!((margin_top, side_top), (3, 8));
    assert_eq!((side_bottom, margin_bottom), (28, 3));
    assert!(
        side_bottom > 3 * side_top,
        "the bottom margin is thicker than the top"
    );
    // The side margins match the top; the corners are the background colour.
    let row = h / 2;
    let back_left = (0..w).take_while(|&x| px(&out, w, x, row) == back).count() as u32;
    let side_left = (back_left..w)
        .take_while(|&x| px(&out, w, x, row) == card)
        .count() as u32;
    assert_eq!(
        back_left + side_left,
        left,
        "the photo starts after the card's left side"
    );
    assert_eq!(side_left, side_top);
    assert_eq!(px(&out, w, 0, 0), back);
    assert_eq!(px(&out, w, w - 1, h - 1), back);
    // The photo area shows the photo: a smaller copy of the gradient.
    let (pw, ph) = (right - left, bottom - top);
    assert!(
        pw < w && ph < h && pw * 4 > w * 3,
        "the photo is scaled down, not away"
    );
    let (sx, sy) = (pw as f32 / w as f32, ph as f32 / h as f32);
    assert!((sx - sy).abs() < 0.01, "uniform scale {sx} {sy}");
    let mut distinct = std::collections::HashSet::new();
    for y in top..bottom {
        for x in left..right {
            let got = px(&out, w, x, y);
            distinct.insert(got);
            let fx = ((x - left) as f32 + 0.5) / sx - 0.5;
            let fy = ((y - top) as f32 + 0.5) / sy - 0.5;
            let want = [
                fx * 255.0 / (w - 1) as f32,
                fy * 255.0 / (h - 1) as f32,
                128.0,
            ];
            for c in 0..3 {
                assert!(
                    (f32::from(got[c]) - want[c]).abs() <= 3.0,
                    "photo ({x},{y}) channel {c}: {} vs {}",
                    got[c],
                    want[c]
                );
            }
        }
    }
    assert!(
        distinct.len() > 1000,
        "the photo area is not uniform: {}",
        distinct.len()
    );
    // The same widths are fractions of the long side: doubling the size doubles them.
    let (w2, h2) = (480u32, 360u32);
    let (_, _, big) = apply(&stack(op), w2, h2, &gradient(w2, h2), 1);
    let big_top = run_down(&big, w2, h2, w2 / 2, 0, back);
    let big_side = run_down(&big, w2, h2, w2 / 2, big_top, card);
    assert!(
        (i64::from(big_side) - 2 * i64::from(side_top)).abs() <= 1,
        "{big_side}"
    );
}

#[test]
fn museum_matte_sits_between_the_frame_and_the_photo() {
    let (w, h) = (300u32, 225u32);
    let src = gradient(w, h);
    let op = Op::MuseumMatte(Frame::MUSEUM_MATTE);
    let (_, _, out) = apply(&stack(op.clone()), w, h, &src, 1);
    let layout = op.frame_layout(w, h).unwrap();
    let [left, top, right, bottom] = layout.photo_rect().map(|v| v as u32);
    let (matte, frame) = ([0x1au8, 0x0e, 0x03], [0xf0u8, 0xea, 0xe4]);
    let mid = w / 2;
    // Down the middle: the frame band, then the matte, then the photo.
    let frame_rows = run_down(&out, w, h, mid, 0, frame);
    let matte_rows = run_down(&out, w, h, mid, frame_rows, matte);
    assert_eq!(frame_rows, 4, "the frame band is 0.012 of the long side");
    assert_eq!(
        frame_rows + matte_rows,
        top,
        "the matte fills up to the photo"
    );
    assert_eq!(matte_rows, 18);
    // The same in from the left edge, and at the bottom and right.
    let row = h / 2;
    let left_frame = (0..w).take_while(|&x| px(&out, w, x, row) == frame).count() as u32;
    let left_matte = (left_frame..w)
        .take_while(|&x| px(&out, w, x, row) == matte)
        .count() as u32;
    assert_eq!(left_frame, 4);
    assert_eq!(left_frame + left_matte, left);
    assert!(left_matte >= 18, "the matte is at least its width");
    assert_eq!(px(&out, w, mid, bottom), matte);
    assert_eq!(px(&out, w, right, row), matte);
    assert_eq!(px(&out, w, w - 1, h - 1), frame);
    // Inside the photo rectangle the picture shows; it is not a flat colour.
    let a = px(&out, w, left + 1, top + 1);
    let b = px(&out, w, right - 2, bottom - 2);
    assert!(a != b && a != matte && b != matte, "{a:?} {b:?}");
}

#[test]
fn drop_shadow_is_darker_on_the_side_away_from_the_light() {
    let (w, h) = (300u32, 200u32);
    let src = gradient(w, h);
    let background = [255u8, 255, 255];
    // (light angle, probe on the shadow side, probe on the light side)
    for angle in [90.0f32, 270.0, 0.0, 180.0] {
        let frame = Frame::DROP_SHADOW.with_angle(angle).unwrap();
        let op = Op::DropShadow(frame);
        let (_, _, out) = apply(&stack(op.clone()), w, h, &src, 1);
        let layout = op.frame_layout(w, h).unwrap();
        let [left, top, right, bottom] = layout.photo_rect().map(|v| v as u32);
        let (cx, cy) = ((left + right) / 2, (top + bottom) / 2);
        let (dark, lit) = match angle as u32 {
            90 => ((cx, bottom + 1), (cx, top - 2)),
            270 => ((cx, top - 2), (cx, bottom + 1)),
            0 => ((left - 2, cy), (right + 1, cy)),
            _ => ((right + 1, cy), (left - 2, cy)),
        };
        let d = px(&out, w, dark.0, dark.1);
        let l = px(&out, w, lit.0, lit.1);
        assert_eq!(
            l, background,
            "angle {angle}: the lit side is plain background"
        );
        for c in 0..3 {
            assert!(
                d[c] < 180,
                "angle {angle}: the shadow side is darker: {d:?}"
            );
        }
        // Far from the photo it is background again.
        assert_eq!(px(&out, w, 1, 1), background);
        assert_eq!(px(&out, w, w - 2, h - 2), background);
        // The photo is drawn on top of its shadow.
        let inside = px(&out, w, cx, cy);
        assert!(inside != d && inside[2] == 128, "{inside:?}");
    }
    // A zero margin is the identity; the default is not.
    let none = Frame::new(0.0, 0.012, 90.0, [0; 3], [255; 3]).unwrap();
    assert!(Op::DropShadow(none).is_identity());
    assert!(!Op::DropShadow(Frame::DROP_SHADOW).is_identity());
}

#[test]
fn the_five_frames_round_trip_through_the_sidecar() {
    let ops = [
        Op::Border(Frame::new(0.05, 0.03, 0.0, [10, 20, 30], [200, 100, 50]).unwrap()),
        Op::Polaroid(Frame::POLAROID),
        Op::DropShadow(Frame::DROP_SHADOW.with_angle(135.0).unwrap()),
        Op::MuseumMatte(Frame::MUSEUM_MATTE),
        Op::Cinemascope(0.75),
    ];
    let stack = EditStack::from_ops(ops.clone()).unwrap().with_parity(true);
    let record = StackRecord::V1(stack);
    let mut ini = LosslessIni::parse("");
    write_record(&mut ini, "a.jpg", &record);
    let text = ini.to_string_lossless();
    for line in [
        "border=border(0.05,0.03,0,10,20,30,200,100,50)",
        "polaroid=polaroid(0.035,0.012,0,255,255,255,226,226,226)",
        "dropshadow=dropshadow(0.05,0.012,135,0,0,0,255,255,255)",
        "museummatte=museummatte(0.06,0.012,0,26,14,3,240,234,228)",
        "cinemascope=0.75",
    ] {
        assert!(text.contains(line), "{line} missing from {text}");
    }
    let back = read_record(&LosslessIni::parse(&text), "a.jpg").unwrap();
    assert_eq!(back, record);
    let StackRecord::V1(back) = back else {
        panic!()
    };
    assert_eq!(back.ops(), ops);
    assert_eq!(
        back.ops().iter().map(Op::kind).collect::<Vec<_>>(),
        [
            OpKind::Border,
            OpKind::Polaroid,
            OpKind::DropShadow,
            OpKind::MuseumMatte,
            OpKind::Cinemascope
        ]
    );
    for kind in [
        OpKind::Border,
        OpKind::Polaroid,
        OpKind::DropShadow,
        OpKind::MuseumMatte,
        OpKind::Cinemascope,
    ] {
        assert_eq!(OpKind::from_key(kind.key()), Some(kind));
    }
    // They are laid out after the vignette and before text, so a frame is
    // drawn around the finished picture.
    let pos = |k: OpKind| OpKind::ALL.iter().position(|a| *a == k).unwrap();
    assert_eq!(pos(OpKind::Border), pos(OpKind::Vignette) + 1);
    // The stylise effects follow the frames, and text stays last.
    assert_eq!(pos(OpKind::Infrared), pos(OpKind::Cinemascope) + 1);
    assert_eq!(pos(OpKind::Lomo), pos(OpKind::ComicBook) + 1);
    assert_eq!(pos(OpKind::Text), pos(OpKind::FocalZoom) + 1);
    // Hand-edited out-of-range or short values are refused, not clamped.
    for (kind, bad) in [
        (OpKind::Border, "border(0.5,0.03,0,0,0,0,1,1,1)"),
        (OpKind::Border, "border(0.05,0.03,0,0,0,0,1,1)"),
        (OpKind::Border, "border(0.05,0.03,0,0,0,300,1,1,1)"),
        (OpKind::DropShadow, "dropshadow(0.05,0.01,400,0,0,0,1,1,1)"),
        (OpKind::Polaroid, "polaroid(-0.1,0.01,0,0,0,0,1,1,1)"),
        (OpKind::MuseumMatte, "museummatte(nan,0.01,0,0,0,0,1,1,1)"),
        (OpKind::Cinemascope, "1.5"),
        (OpKind::Cinemascope, "-0.1"),
    ] {
        assert!(Op::parse(kind, bad).is_err(), "{kind:?} {bad}");
    }
    assert!(Frame::new(0.2, 0.0, 0.0, [0; 3], [0; 3]).is_err());
}

#[test]
fn a_frame_renders_the_same_in_every_version_and_bands_like_the_whole() {
    let src = load_fixture();
    for (name, op) in tiles() {
        let v4 = render_at(RenderVersion::V4, std::slice::from_ref(&op), 256, 192, &src).2;
        assert_ne!(v4, src, "{name}: a vacuous case proves nothing");
        // The version 1 byte path is the version 4 one for an op without a parity twin.
        assert_eq!(
            render_at(RenderVersion::V1, std::slice::from_ref(&op), 256, 192, &src).2,
            v4,
            "{name}"
        );
        // The float renderers interpolate on the same encoded values, to a code or two.
        for version in [RenderVersion::V2, RenderVersion::V5] {
            let float = render_at(version, std::slice::from_ref(&op), 256, 192, &src).2;
            let worst = v4
                .iter()
                .zip(&float)
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap();
            assert!(worst <= 2, "{name} {version:?}: worst difference {worst}");
        }
    }
    // Border and Cinemascope read their place from the band: rows in three
    // pieces give the whole image's bytes.
    let (w, h) = (256u32, 192u32);
    for op in [Op::Border(Frame::BORDER), Op::Cinemascope(1.0)] {
        let whole = apply(&stack(op.clone()), w, h, &src, 1).2;
        let mut banded = src.clone();
        let rows = 64usize;
        for (i, band) in banded.chunks_mut(rows * w as usize * 4).enumerate() {
            let bh = (band.len() / (w as usize * 4)) as u32;
            let at = Band {
                top: (i * rows) as u32,
                full_height: h,
            };
            apply_band(&stack(op.clone()), w, bh, band, 1, at);
        }
        assert_eq!(banded, whole, "{:?}", op.kind());
    }
}

/// A 97 by 71 source with gradients.
fn gradient_source() -> LinearImage {
    let (w, h) = (97u32, 71u32);
    let mut rgba = Vec::new();
    for y in 0..h {
        for x in 0..w {
            rgba.extend_from_slice(&[
                ((x * 37 + y * 11 + (x ^ y) * 3) & 255) as u8,
                ((x * 7 + y * 29 + (x * y) % 31) & 255) as u8,
                ((x * 19 + y * 13 + (x ^ (y * 3)) * 5) & 255) as u8,
                255,
            ]);
        }
    }
    LinearImage::from_srgb8(w, h, &rgba).unwrap()
}

#[test]
fn tiled_frames_equal_the_contiguous_render() {
    let source = gradient_source();
    let governor = MemoryGovernor::new(64 << 20).unwrap();
    let tiles_geometry = TileGeometry { edge: 16, halo: 1 };
    let mut cases: Vec<(String, Vec<Op>)> = tiles()
        .into_iter()
        .map(|(name, op)| (name.to_string(), vec![op]))
        .collect();
    cases.push((
        "polaroid, a smaller scale".into(),
        vec![Op::Polaroid(
            Frame::new(0.1, 0.1, 0.0, [250, 240, 230], [20, 30, 40]).unwrap(),
        )],
    ));
    cases.push((
        "drop shadow, a side light".into(),
        vec![Op::DropShadow(Frame::DROP_SHADOW.with_angle(20.0).unwrap())],
    ));
    cases.push((
        "vignette, polaroid and cinemascope".into(),
        vec![
            Op::Vignette(Vignette::DEFAULT),
            Op::Polaroid(Frame::POLAROID),
            Op::Cinemascope(1.0),
        ],
    ));
    for (label, ops) in cases {
        let record = StackRecord::V2(FloatStack::from_ops(ops).unwrap());
        let want = render_linear_diagnostic(&record, source.clone(), 1).unwrap();
        assert_ne!(want, source, "{label}: a vacuous case proves nothing");
        for spill in [false, true] {
            let tiled = if spill {
                TiledImage::spill_from_linear(&source, 16, 1, &governor).unwrap()
            } else {
                TiledImage::from_linear(&source, 16, 1, &governor).unwrap()
            };
            assert!(tiled.tile_grid().0 > 1 && tiled.tile_grid().1 > 1);
            let out = render_tiled(&record, tiled, 1, &governor, tiles_geometry).unwrap();
            let got = out.to_linear_diagnostic().unwrap();
            drop(out);
            assert_eq!(
                (got.width(), got.height()),
                (want.width(), want.height()),
                "{label}"
            );
            for (i, (g, w)) in got.pixels().iter().zip(want.pixels()).enumerate() {
                for c in 0..4 {
                    assert!(
                        (g[c] - w[c]).abs() <= 1e-6,
                        "{label} (spill {spill}) pixel {i} channel {c}: tiled {} vs whole {}",
                        g[c],
                        w[c]
                    );
                }
            }
        }
    }
}
