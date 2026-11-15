//! Effects tabs 4 and 5, look batch: Lomo-ish, Holga-ish, HDR-ish, Orton-ish,
//! 1960's (colour part only), Cross Process, Boost, Soften and Focal Zoom.
//!
//! Real pixels throughout: each look runs over the Picasa fixture or a
//! synthetic photo, the sidecar is written and read back, and the tiled
//! renderer is compared with the contiguous one. Picasa parity is unverified:
//! no Picasa pixel reference exists for these effects, and the arguments of
//! their filter lines are not decoded.

#[path = "support/picasa_parity.rs"]
mod picasa_parity;

use fotella_catalog::LosslessIni;
use fotella_core::MemoryGovernor;
use fotella_edit::{
    apply, read_record, render_linear_diagnostic, render_tiled, write_record, EditStack,
    FloatStack, Op, OpKind, RenderVersion, StackRecord, TileGeometry,
};
use fotella_image::tiled::TiledImage;
use fotella_image::LinearImage;
use picasa_parity::{load_fixture, render_at, FIXTURE_H as H, FIXTURE_W as W};

type Maker = fn(f32) -> Op;

const ALL: [(&str, Maker); 9] = [
    ("lomo", Op::Lomo),
    ("holga", Op::Holga),
    ("hdr", Op::Hdr),
    ("orton", Op::Orton),
    ("sixties", Op::Sixties),
    ("crossprocess", Op::CrossProcess),
    ("boost", Op::Boost),
    ("soften", Op::Soften),
    ("focalzoom", Op::FocalZoom),
];

fn run(op: Op, w: u32, h: u32, src: &[u8]) -> Vec<u8> {
    let stack = EditStack::from_ops([op]).unwrap().with_parity(true);
    apply(&stack, w, h, src, 1).2
}

fn fixture_run(op: Op) -> Vec<u8> {
    run(op, W, H, &load_fixture())
}

fn luma(p: &[u8]) -> f64 {
    0.2126 * f64::from(p[0]) + 0.7152 * f64::from(p[1]) + 0.0722 * f64::from(p[2])
}

/// A rectangle of the fixture, `(x0, y0, x1, y1)` exclusive at the far end.
type Rect = (u32, u32, u32, u32);
const WHOLE: Rect = (0, 0, W, H);
const CENTRE: Rect = (96, 72, 160, 120);
const CORNERS: [Rect; 4] = [
    (0, 0, 16, 16),
    (W - 16, 0, W, 16),
    (0, H - 16, 16, H),
    (W - 16, H - 16, W, H),
];
/// Mid-left and mid-right strips: far from the centre but not in the black corners.
const SIDES: [Rect; 2] = [(0, 72, 24, 120), (W - 24, 72, W, 120)];

fn lumas(buf: &[u8], r: Rect) -> Vec<f64> {
    let mut v = Vec::new();
    for y in r.1..r.3 {
        for x in r.0..r.2 {
            let i = ((y * W + x) * 4) as usize;
            v.push(luma(&buf[i..i + 4]));
        }
    }
    v
}

fn mean_luma(buf: &[u8], rects: &[Rect]) -> f64 {
    let all: Vec<f64> = rects.iter().flat_map(|r| lumas(buf, *r)).collect();
    all.iter().sum::<f64>() / all.len() as f64
}

fn std_luma(buf: &[u8], r: Rect) -> f64 {
    let v = lumas(buf, r);
    let m = v.iter().sum::<f64>() / v.len() as f64;
    (v.iter().map(|x| (x - m) * (x - m)).sum::<f64>() / v.len() as f64).sqrt()
}

fn mean_channel(buf: &[u8], r: Rect, c: usize) -> f64 {
    let mut sum = 0.0;
    let mut n = 0.0;
    for y in r.1..r.3 {
        for x in r.0..r.2 {
            sum += f64::from(buf[((y * W + x) * 4) as usize + c]);
            n += 1.0;
        }
    }
    sum / n
}

/// Mean colourfulness over a rectangle: the spread between the largest and
/// smallest channel, as a share of full scale.
fn saturation(buf: &[u8], r: Rect) -> f64 {
    let mut sum = 0.0;
    let mut n = 0.0;
    for y in r.1..r.3 {
        for x in r.0..r.2 {
            let i = ((y * W + x) * 4) as usize;
            let hi = buf[i..i + 3].iter().max().unwrap();
            let lo = buf[i..i + 3].iter().min().unwrap();
            sum += f64::from(hi - lo) / 255.0;
            n += 1.0;
        }
    }
    sum / n
}

/// Variance of the 4-neighbour Laplacian of the luma over the interior of `r`.
fn laplacian_variance(buf: &[u8], r: Rect) -> f64 {
    let at = |x: u32, y: u32| luma(&buf[((y * W + x) * 4) as usize..][..4]);
    let mut v = Vec::new();
    for y in r.1.max(1)..r.3.min(H - 1) {
        for x in r.0.max(1)..r.2.min(W - 1) {
            v.push(at(x - 1, y) + at(x + 1, y) + at(x, y - 1) + at(x, y + 1) - 4.0 * at(x, y));
        }
    }
    let m = v.iter().sum::<f64>() / v.len() as f64;
    v.iter().map(|x| (x - m) * (x - m)).sum::<f64>() / v.len() as f64
}

/// The Laplacian variance over the squared mean luma: a sharpness measure that
/// a plain darkening does not change.
fn relative_sharpness(buf: &[u8], rects: &[Rect]) -> f64 {
    let lap: f64 = rects
        .iter()
        .map(|r| laplacian_variance(buf, *r))
        .sum::<f64>()
        / rects.len() as f64;
    let m = mean_luma(buf, rects);
    lap / (m * m)
}

/// A photo of one flat grey square per level, `(w, h, rgba)`, 16 pixels each.
fn flat_greys(levels: &[u8]) -> (u32, u32, Vec<u8>) {
    let (w, h) = (16 * levels.len() as u32, 16u32);
    let mut rgba = Vec::new();
    for _ in 0..h {
        for x in 0..w {
            let g = levels[(x / 16) as usize];
            rgba.extend_from_slice(&[g, g, g, 255]);
        }
    }
    (w, h, rgba)
}

#[test]
fn boost_raises_saturation_and_contrast() {
    let src = load_fixture();
    let out = fixture_run(Op::Boost(1.0));
    let (s0, s1) = (saturation(&src, WHOLE), saturation(&out, WHOLE));
    assert!(s1 > s0 * 1.08, "saturation {s0:.3} -> {s1:.3}");
    let (c0, c1) = (std_luma(&src, WHOLE), std_luma(&out, WHOLE));
    assert!(c1 > c0 * 1.1, "contrast (luma sd) {c0:.2} -> {c1:.2}");
    // Alpha is kept.
    assert!(out.chunks(4).all(|p| p[3] == 255));
}

#[test]
fn soften_lowers_the_laplacian_variance() {
    let src = load_fixture();
    let out = fixture_run(Op::Soften(1.0));
    let (l0, l1) = (
        laplacian_variance(&src, WHOLE),
        laplacian_variance(&out, WHOLE),
    );
    assert!(l1 < l0 * 0.6, "laplacian variance {l0:.1} -> {l1:.1}");
    // Softening moves no brightness: the mean stays put.
    let (m0, m1) = (mean_luma(&src, &[WHOLE]), mean_luma(&out, &[WHOLE]));
    assert!((m0 - m1).abs() < 3.0, "mean {m0:.1} -> {m1:.1}");
}

#[test]
fn hdr_raises_local_contrast_and_keeps_the_mean() {
    let src = load_fixture();
    let out = fixture_run(Op::Hdr(1.0));
    let (l0, l1) = (
        laplacian_variance(&src, WHOLE),
        laplacian_variance(&out, WHOLE),
    );
    assert!(l1 > l0 * 1.3, "laplacian variance {l0:.1} -> {l1:.1}");
    let (m0, m1) = (mean_luma(&src, &[WHOLE]), mean_luma(&out, &[WHOLE]));
    assert!((m0 - m1).abs() <= 3.0, "mean luma {m0:.2} -> {m1:.2}");
}

#[test]
fn lomo_darkens_the_corners_and_saturates() {
    let src = load_fixture();
    let out = fixture_run(Op::Lomo(1.0));
    let (corner, centre) = (mean_luma(&out, &CORNERS), mean_luma(&out, &[CENTRE]));
    assert!(
        corner < centre * 0.8,
        "corner {corner:.1} vs centre {centre:.1}"
    );
    let (c0, k0) = (mean_luma(&src, &CORNERS), mean_luma(&src, &[CENTRE]));
    assert!(
        corner / centre < 0.5 * (c0 / k0),
        "corner/centre {:.2} vs source {:.2}",
        corner / centre,
        c0 / k0
    );
    // The middle of the frame is more saturated and more contrasty.
    let (s0, s1) = (saturation(&src, CENTRE), saturation(&out, CENTRE));
    assert!(s1 > s0 * 1.12, "centre saturation {s0:.3} -> {s1:.3}");
    assert!(std_luma(&out, CENTRE) > std_luma(&src, CENTRE));
}

#[test]
fn holga_has_dark_corners_and_a_blurrier_edge_than_centre() {
    let src = load_fixture();
    let out = fixture_run(Op::Holga(1.0));
    let (corner, centre) = (mean_luma(&out, &CORNERS), mean_luma(&out, &[CENTRE]));
    let (c0, k0) = (mean_luma(&src, &CORNERS), mean_luma(&src, &[CENTRE]));
    assert!(
        corner < centre * 0.5,
        "corner {corner:.1} vs centre {centre:.1}"
    );
    assert!(corner / centre < 0.5 * (c0 / k0));
    // Sharpness is measured relative to brightness, so the darkening of the
    // edge does not count as blur: only the blur lowers it.
    let edge_kept = relative_sharpness(&out, &SIDES) / relative_sharpness(&src, &SIDES);
    let centre_kept = relative_sharpness(&out, &[CENTRE]) / relative_sharpness(&src, &[CENTRE]);
    assert!(
        edge_kept < 0.6 * centre_kept,
        "edge keeps {edge_kept:.2} of its sharpness, centre {centre_kept:.2}"
    );
    // The colour shifts toward warm: red gains on blue over the whole frame.
    let shift = |buf: &[u8]| mean_channel(buf, CENTRE, 0) - mean_channel(buf, CENTRE, 2);
    assert!(shift(&out) > shift(&src) + 3.0);
}

#[test]
fn orton_is_brighter_and_less_sharp() {
    let src = load_fixture();
    let out = fixture_run(Op::Orton(1.0));
    let (m0, m1) = (mean_luma(&src, &[WHOLE]), mean_luma(&out, &[WHOLE]));
    assert!(m1 > m0 + 8.0, "mean luma {m0:.1} -> {m1:.1}");
    let (l0, l1) = (
        laplacian_variance(&src, WHOLE),
        laplacian_variance(&out, WHOLE),
    );
    assert!(l1 < l0 * 0.8, "laplacian variance {l0:.1} -> {l1:.1}");
}

#[test]
fn cross_process_greens_the_highlights_and_blues_the_shadows() {
    // On flat greys, so the check is on the curves alone.
    let (w, h, src) = flat_greys(&[20, 40, 128, 215, 240]);
    let out = run(Op::CrossProcess(1.0), w, h, &src);
    let at = |i: u32| -> [u8; 4] {
        let o = ((8 * w + i * 16 + 8) * 4) as usize;
        [out[o], out[o + 1], out[o + 2], out[o + 3]]
    };
    for i in [0, 1] {
        let p = at(i);
        assert!(p[2] > p[0] + 8, "shadow {i}: blue over red {p:?}");
    }
    for i in [3, 4] {
        let p = at(i);
        assert!(p[1] > p[2] + 8, "highlight {i}: green over blue {p:?}");
        assert!(p[0] > p[2], "highlight {i}: yellow cast {p:?}");
    }
    // On the photo too: the shadows of the picture lean blue, the highlights green.
    let photo = load_fixture();
    let res = fixture_run(Op::CrossProcess(1.0));
    let mut dark = (0.0, 0.0, 0.0);
    let mut light = (0.0, 0.0, 0.0);
    for (s, o) in photo.chunks(4).zip(res.chunks(4)) {
        let l = luma(s);
        let bucket = if l < 50.0 {
            &mut dark
        } else if l > 200.0 {
            &mut light
        } else {
            continue;
        };
        bucket.0 += 1.0;
        bucket.1 += f64::from(o[0]) - f64::from(o[2]);
        bucket.2 += f64::from(o[1]) - f64::from(o[2]);
    }
    assert!(dark.0 > 100.0 && light.0 > 100.0, "fixture has both ends");
    assert!(dark.1 / dark.0 < 0.0, "shadows: blue over red");
    assert!(light.2 / light.0 > 0.0, "highlights: green over blue");
}

#[test]
fn sixties_lowers_contrast_and_warms() {
    let src = load_fixture();
    let out = fixture_run(Op::Sixties(1.0));
    let (c0, c1) = (std_luma(&src, WHOLE), std_luma(&out, WHOLE));
    assert!(c1 < c0 * 0.9, "contrast (luma sd) {c0:.2} -> {c1:.2}");
    let warmth = |buf: &[u8]| mean_channel(buf, WHOLE, 0) - mean_channel(buf, WHOLE, 2);
    assert!(
        warmth(&out) > warmth(&src) + 8.0,
        "red minus blue {:.1} -> {:.1}",
        warmth(&src),
        warmth(&out)
    );
    // Faded: black is lifted, so the darkest greys are no longer black.
    let (w, h, black) = flat_greys(&[0, 255]);
    let faded = run(Op::Sixties(1.0), w, h, &black);
    assert!(
        faded[0] >= 15 && faded[1] >= 15 && faded[2] >= 10,
        "{:?}",
        &faded[..4]
    );
}

#[test]
fn focal_zoom_keeps_the_centre_and_blurs_the_edges() {
    let src = load_fixture();
    let out = fixture_run(Op::FocalZoom(1.0));
    let centre = (96, 72, 160, 120);
    for y in centre.1..centre.3 {
        for x in centre.0..centre.2 {
            let i = ((y * W + x) * 4) as usize;
            for c in 0..3 {
                assert!(
                    src[i + c].abs_diff(out[i + c]) <= 2,
                    "centre pixel ({x},{y}) channel {c}: {} -> {}",
                    src[i + c],
                    out[i + c]
                );
            }
        }
    }
    let edges: [Rect; 2] = [(0, 0, 40, H), (W - 40, 0, W, H)];
    for e in edges {
        let (l0, l1) = (laplacian_variance(&src, e), laplacian_variance(&out, e));
        assert!(
            l1 < l0 * 0.8,
            "edge {e:?}: laplacian variance {l0:.1} -> {l1:.1}"
        );
    }
    assert_ne!(src, out);
}

#[test]
fn amount_zero_is_the_identity_for_every_look() {
    let src = load_fixture();
    for (name, make) in ALL {
        for parity in [false, true] {
            let stack = EditStack::from_ops([make(0.0)])
                .unwrap()
                .with_parity(parity);
            let out = apply(&stack, W, H, &src, 1).2;
            assert_eq!(out, src, "{name} at 0 (parity {parity})");
        }
        // The float renderer too.
        let record = StackRecord::V2(FloatStack::from_ops([make(0.0)]).unwrap());
        let image = LinearImage::from_srgb8(W, H, &src).unwrap();
        let out = render_linear_diagnostic(&record, image.clone(), 1).unwrap();
        assert_eq!(out, image, "{name} at 0 (float)");
        // And every look at 1 changes the photo.
        assert_ne!(fixture_run(make(1.0)), src, "{name} at 1 does something");
    }
}

#[test]
fn a_look_blends_in_with_its_amount() {
    let src = load_fixture();
    for (name, make) in ALL {
        let full = fixture_run(make(1.0));
        let half = fixture_run(make(0.5));
        let dist = |a: &[u8], b: &[u8]| -> f64 {
            a.iter()
                .zip(b)
                .map(|(x, y)| f64::from(x.abs_diff(*y)))
                .sum::<f64>()
                / a.len() as f64
        };
        let (d_half, d_full) = (dist(&half, &src), dist(&full, &src));
        assert!(
            d_half > 0.0 && d_half < d_full,
            "{name}: half moves {d_half:.2}, full {d_full:.2}"
        );
    }
}

#[test]
fn the_looks_render_the_same_in_every_stack_version() {
    let src = load_fixture();
    for (name, make) in ALL {
        let v1 = render_at(RenderVersion::V1, &[make(0.8)], W, H, &src).2;
        let v4 = render_at(RenderVersion::V4, &[make(0.8)], W, H, &src).2;
        assert_eq!(v1, v4, "{name}: V1 and V4 bytes");
        // The float versions agree with the byte kernels within one code value.
        for version in [RenderVersion::V2, RenderVersion::V5] {
            let (_, _, f) = render_at(version, &[make(0.8)], W, H, &src);
            let worst = v1
                .iter()
                .zip(&f)
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap();
            assert!(worst <= 1, "{name}: {version:?} differs from V1 by {worst}");
        }
    }
}

#[test]
fn the_nine_ops_round_trip_through_the_sidecar() {
    let ops = [
        Op::Lomo(1.0),
        Op::Holga(0.75),
        Op::Hdr(0.5),
        Op::Orton(0.25),
        Op::Sixties(1.0),
        Op::CrossProcess(0.5),
        Op::Boost(1.0),
        Op::Soften(0.75),
        Op::FocalZoom(0.5),
    ];
    let record = StackRecord::V1(EditStack::from_ops(ops.clone()).unwrap());
    let mut ini = LosslessIni::parse("");
    write_record(&mut ini, "a.jpg", &record);
    let text = ini.to_string_lossless();
    for line in [
        "lomo=1",
        "holga=0.75",
        "hdr=0.5",
        "orton=0.25",
        "sixties=1",
        "crossprocess=0.5",
        "boost=1",
        "soften=0.75",
        "focalzoom=0.5",
    ] {
        assert!(text.contains(line), "{line} missing from {text}");
    }
    let back = read_record(&LosslessIni::parse(&text), "a.jpg").unwrap();
    assert_eq!(back, record);
    let StackRecord::V1(back) = back else {
        panic!()
    };
    // Canonical order, whatever the order set.
    assert_eq!(
        back.ops().iter().map(Op::kind).collect::<Vec<_>>(),
        [
            OpKind::Lomo,
            OpKind::Holga,
            OpKind::Hdr,
            OpKind::Orton,
            OpKind::Sixties,
            OpKind::CrossProcess,
            OpKind::Boost,
            OpKind::Soften,
            OpKind::FocalZoom
        ]
    );
    let all = OpKind::ALL;
    let at = |k: OpKind| all.iter().position(|a| *a == k).unwrap();
    assert_eq!(at(OpKind::Lomo), at(OpKind::ComicBook) + 1);
    assert_eq!(at(OpKind::Text), at(OpKind::FocalZoom) + 1);
    for (key, make) in ALL {
        let kind = make(0.0).kind();
        assert_eq!(kind.key(), key);
        assert_eq!(OpKind::from_key(key), Some(kind));
        assert_eq!(kind.identity(), Some(0.0));
        assert!(Op::parse(kind, "1.5").is_err(), "{key} above range");
        assert!(Op::parse(kind, "-0.1").is_err(), "{key} below range");
    }
    // A stored sidecar keeps its bytes through a read and a write.
    let mut again = LosslessIni::parse(&text);
    write_record(&mut again, "a.jpg", &record);
    assert_eq!(again.to_string_lossless(), text);
}

/// A 61 by 43 test source with texture.
fn textured_source() -> LinearImage {
    let (w, h) = (61u32, 43u32);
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
fn tiled_looks_equal_the_contiguous_render() {
    let source = textured_source();
    let governor = MemoryGovernor::new(64 << 20).unwrap();
    // The widest pass here is HDR at radius 4 and Focal Zoom at reach 5.
    let tiles = TileGeometry { edge: 16, halo: 12 };
    let mut cases: Vec<(String, Vec<Op>)> = Vec::new();
    for (name, make) in ALL {
        cases.push((name.to_string(), vec![make(1.0)]));
        cases.push((format!("{name} (half)"), vec![make(0.5)]));
    }
    cases.push((
        "holga then soften".into(),
        vec![Op::Holga(0.7), Op::Soften(0.9)],
    ));
    cases.push((
        "lomo then boost then focal zoom".into(),
        vec![Op::Lomo(0.6), Op::Boost(0.8), Op::FocalZoom(1.0)],
    ));
    for (label, ops) in cases {
        let record = StackRecord::V2(FloatStack::from_ops(ops).unwrap());
        let want = render_linear_diagnostic(&record, source.clone(), 1).unwrap();
        assert_ne!(want, source, "{label}: a vacuous case proves nothing");
        for spill in [false, true] {
            let tiled = if spill {
                TiledImage::spill_from_linear(&source, 16, 12, &governor).unwrap()
            } else {
                TiledImage::from_linear(&source, 16, 12, &governor).unwrap()
            };
            assert!(tiled.tile_grid().0 > 1 && tiled.tile_grid().1 > 1);
            let out = render_tiled(&record, tiled, 1, &governor, tiles).unwrap();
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

#[test]
fn a_tiled_look_refuses_a_halo_smaller_than_its_reach() {
    let source = textured_source();
    let governor = MemoryGovernor::new(64 << 20).unwrap();
    let tiled = TiledImage::from_linear(&source, 16, 1, &governor).unwrap();
    let record = StackRecord::V2(FloatStack::from_ops([Op::Hdr(1.0)]).unwrap());
    let tiles = TileGeometry { edge: 16, halo: 1 };
    assert!(render_tiled(&record, tiled, 1, &governor, tiles).is_err());
}
