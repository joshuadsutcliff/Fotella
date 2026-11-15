//! Effects tabs 4 and 5, stylise batch: Infrared Film, Heat Map, Duo-Tone,
//! Pencil Sketch, Neon and Comic Book.
//!
//! Real pixels throughout: each kernel runs over synthetic photos with known
//! structure (ramps, flat areas, a hard edge), the sidecar is written and read
//! back, and the tiled renderer is compared with the contiguous one. Picasa
//! parity is unverified: no Picasa pixel reference exists for these effects.

use fotella_catalog::LosslessIni;
use fotella_core::MemoryGovernor;
use fotella_edit::{
    apply, read_record, render_linear_diagnostic, render_tiled, write_record, EditStack,
    FloatStack, Op, OpKind, StackRecord, TileGeometry,
};
use fotella_image::tiled::TiledImage;
use fotella_image::LinearImage;

fn stack(op: Op) -> EditStack {
    EditStack::from_ops([op]).unwrap().with_parity(true)
}

fn run(op: Op, w: u32, h: u32, src: &[u8]) -> Vec<u8> {
    apply(&stack(op), w, h, src, 1).2
}

fn px(buf: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * w + x) * 4) as usize;
    [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
}

/// A 256 by 4 grey ramp: column `x` is grey `x`.
fn grey_ramp() -> (u32, u32, Vec<u8>) {
    let (w, h) = (256u32, 4u32);
    let mut rgba = Vec::new();
    for _ in 0..h {
        for x in 0..w {
            rgba.extend_from_slice(&[x as u8, x as u8, x as u8, 255]);
        }
    }
    (w, h, rgba)
}

/// A 64 by 40 photo whose left half is `a` and right half is `b`; the hard
/// edge sits between columns 31 and 32.
fn two_halves(a: [u8; 3], b: [u8; 3]) -> (u32, u32, Vec<u8>) {
    let (w, h) = (64u32, 40u32);
    let mut rgba = Vec::new();
    for _ in 0..h {
        for x in 0..w {
            let c = if x < w / 2 { a } else { b };
            rgba.extend_from_slice(&[c[0], c[1], c[2], 255]);
        }
    }
    (w, h, rgba)
}

fn within(a: u8, b: u8, tol: i32) -> bool {
    (i32::from(a) - i32::from(b)).abs() <= tol
}

#[test]
fn heat_map_runs_from_cold_blue_to_hot_red() {
    let (w, h, src) = grey_ramp();
    let out = run(Op::HeatMap(1.0), w, h, &src);
    let dark = px(&out, w, 0, 1);
    let bright = px(&out, w, 255, 1);
    assert!(dark[2] > dark[0] + 100, "the dark end is blue: {dark:?}");
    assert!(
        bright[0] > bright[2] + 100,
        "the bright end is red: {bright:?}"
    );
    assert_eq!(dark[3], 255, "alpha is kept");
    // The middle of the ramp passes through green.
    let mid = px(&out, w, 140, 1);
    assert!(
        mid[1] > mid[0] && mid[1] > mid[2],
        "mid grey is green: {mid:?}"
    );
    // Many distinct colours: it is a gradient, not a threshold.
    let mut seen = std::collections::HashSet::new();
    for x in 0..w {
        let p = px(&out, w, x, 0);
        seen.insert([p[0], p[1], p[2]]);
    }
    assert!(seen.len() > 100, "{} distinct colours", seen.len());
    // Amount zero is an exact no-op.
    assert_eq!(run(Op::HeatMap(0.0), w, h, &src), src);
}

#[test]
fn duo_tone_maps_black_and_white_to_its_two_colours() {
    let (w, h, src) = grey_ramp();
    let out = run(Op::DuoTone(1.0), w, h, &src);
    let black = px(&out, w, 0, 0);
    let white = px(&out, w, 255, 0);
    for (got, want) in [(black, [0x00u8, 0x44, 0x88]), (white, [0xff, 0xff, 0x00])] {
        for c in 0..3 {
            assert!(within(got[c], want[c], 2), "{got:?} vs {want:?}");
        }
    }
    // Mid grey lands between them, and the red channel only rises.
    let reds: Vec<u8> = (0..w).map(|x| px(&out, w, x, 0)[0]).collect();
    assert!(reds.windows(2).all(|p| p[0] <= p[1]), "red is monotone");
    let blues: Vec<u8> = (0..w).map(|x| px(&out, w, x, 0)[2]).collect();
    assert!(blues.windows(2).all(|p| p[0] >= p[1]), "blue is monotone");
    assert_eq!(run(Op::DuoTone(0.0), w, h, &src), src);
}

#[test]
fn infrared_changes_the_photo_and_lifts_green_over_blue() {
    let (w, h) = (32u32, 8u32);
    let mut src = Vec::new();
    for _ in 0..h {
        for x in 0..w {
            let c = if x < w / 2 {
                [0u8, 255, 0]
            } else {
                [0, 0, 255]
            };
            src.extend_from_slice(&[c[0], c[1], c[2], 255]);
        }
    }
    let out = run(Op::Infrared(1.0), w, h, &src);
    assert_ne!(out, src, "the effect changes the photo");
    let sum = |p: [u8; 4]| u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]);
    let green = px(&out, w, 4, 4);
    let blue = px(&out, w, 28, 4);
    assert!(
        sum(green) > sum(blue) + 300,
        "green {green:?} should be far brighter than blue {blue:?}"
    );
    // Foliage-like green goes near white; sky-like blue goes dark.
    assert!(green[1] >= 240, "{green:?}");
    assert!(blue[1] <= 20, "{blue:?}");
    assert_eq!(run(Op::Infrared(0.0), w, h, &src), src);
}

#[test]
fn pencil_sketch_whitens_flat_areas_darkens_edges_and_is_grey() {
    let (w, h, src) = two_halves([30, 20, 60], [230, 200, 120]);
    let out = run(Op::PencilSketch(1.0), w, h, &src);
    for (x, y) in [(5, 20), (58, 20), (10, 3), (55, 36)] {
        let p = px(&out, w, x, y);
        assert!(
            p[0] >= 240 && p[1] >= 240 && p[2] >= 240,
            "flat ({x},{y}): {p:?}"
        );
    }
    // The dark side of the edge keeps a line.
    let edge = px(&out, w, 31, 20);
    assert!(edge[0] < 100, "edge pixel {edge:?}");
    // Greyscale everywhere.
    for y in 0..h {
        for x in 0..w {
            let p = px(&out, w, x, y);
            assert!(p[0] == p[1] && p[1] == p[2], "({x},{y}) {p:?} is not grey");
            assert_eq!(p[3], 255);
        }
    }
    assert_eq!(run(Op::PencilSketch(0.0), w, h, &src), src);
}

#[test]
fn neon_blacks_flat_areas_and_lights_edges_red() {
    let (w, h, src) = two_halves([20, 20, 20], [240, 240, 240]);
    let out = run(Op::Neon(1.0), w, h, &src);
    for (x, y) in [(5, 20), (58, 20)] {
        let p = px(&out, w, x, y);
        assert!(p[0] <= 4 && p[1] <= 4 && p[2] <= 4, "flat ({x},{y}): {p:?}");
    }
    for x in [31, 32] {
        let p = px(&out, w, x, 20);
        assert!(
            p[0] >= 240 && i32::from(p[0]) > i32::from(p[1]) + 100 && p[1] == p[2],
            "edge column {x}: {p:?}"
        );
    }
    assert_eq!(run(Op::Neon(0.0), w, h, &src), src);
}

#[test]
fn comic_book_posterises_flat_colour_and_inks_the_edges() {
    // Flat area: (200, 100, 50) posterised to four levels is (170, 85, 85).
    let (w, h, src) = two_halves([200, 100, 50], [200, 100, 50]);
    let flat = run(Op::ComicBook(1.0), w, h, &src);
    for (x, y) in [(3, 3), (40, 20)] {
        let p = px(&flat, w, x, y);
        for (c, want) in [170u8, 85, 85].into_iter().enumerate() {
            assert!(within(p[c], want, 1), "flat ({x},{y}): {p:?}");
        }
    }
    // Every channel of every pixel is one of the four levels.
    let levels = [0u8, 85, 170, 255];
    let (w, h, src) = two_halves([230, 230, 230], [30, 30, 30]);
    let out = run(Op::ComicBook(1.0), w, h, &src);
    for y in 0..h {
        for x in 0..w {
            let p = px(&out, w, x, y);
            for c in 0..3 {
                assert!(
                    levels.iter().any(|l| within(p[c], *l, 1)),
                    "({x},{y}) {p:?}"
                );
            }
        }
    }
    // The outline: the pixels beside the edge are dark, the far ones are not.
    let near = px(&out, w, 31, 20);
    assert!(near[0] < 40, "outline pixel {near:?}");
    let far = px(&out, w, 8, 20);
    assert!(far[0] >= 250, "flat light area {far:?}");
    assert_eq!(run(Op::ComicBook(0.0), w, h, &src), src);
}

#[test]
fn the_six_ops_round_trip_through_the_sidecar() {
    let ops = [
        Op::Infrared(1.0),
        Op::HeatMap(0.5),
        Op::DuoTone(1.0),
        Op::PencilSketch(0.75),
        Op::Neon(1.0),
        Op::ComicBook(0.25),
    ];
    let stack = EditStack::from_ops(ops.clone()).unwrap();
    let record = StackRecord::V1(stack);
    let mut ini = LosslessIni::parse("");
    write_record(&mut ini, "a.jpg", &record);
    let text = ini.to_string_lossless();
    for line in [
        "infrared=1",
        "heatmap=0.5",
        "duotone=1",
        "pencilsketch=0.75",
        "neon=1",
        "comicbook=0.25",
    ] {
        assert!(text.contains(line), "{line} missing from {text}");
    }
    let back = read_record(&LosslessIni::parse(&text), "a.jpg").unwrap();
    assert_eq!(back, record);
    let StackRecord::V1(back) = back else {
        panic!()
    };
    assert_eq!(
        back.ops().iter().map(Op::kind).collect::<Vec<_>>(),
        [
            OpKind::Infrared,
            OpKind::HeatMap,
            OpKind::DuoTone,
            OpKind::PencilSketch,
            OpKind::Neon,
            OpKind::ComicBook
        ]
    );
    for kind in [
        OpKind::Infrared,
        OpKind::HeatMap,
        OpKind::DuoTone,
        OpKind::PencilSketch,
        OpKind::Neon,
        OpKind::ComicBook,
    ] {
        assert_eq!(OpKind::from_key(kind.key()), Some(kind));
        assert_eq!(kind.identity(), Some(0.0));
        assert!(Op::parse(kind, "1.5").is_err(), "{kind:?} above range");
        assert!(Op::parse(kind, "-0.1").is_err(), "{kind:?} below range");
    }
    // After the frames and before text in the canonical order.
    let all = OpKind::ALL;
    let at = |k: OpKind| all.iter().position(|a| *a == k).unwrap();
    assert!(at(OpKind::Cinemascope) < at(OpKind::Infrared));
    assert!(at(OpKind::ComicBook) < at(OpKind::Text));
}

/// A 61 by 43 test source with gradients.
fn gradient_source() -> LinearImage {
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
fn tiled_stylise_ops_equal_the_contiguous_render() {
    let source = gradient_source();
    let governor = MemoryGovernor::new(64 << 20).unwrap();
    // Pencil Sketch blurs at radius 2 here; Neon and Comic Book read one pixel.
    let tiles = TileGeometry { edge: 16, halo: 12 };
    let cases = [
        ("infrared", vec![Op::Infrared(1.0)]),
        ("heat map", vec![Op::HeatMap(0.8)]),
        ("duo-tone", vec![Op::DuoTone(1.0)]),
        ("pencil sketch", vec![Op::PencilSketch(1.0)]),
        ("pencil sketch (half)", vec![Op::PencilSketch(0.5)]),
        ("neon", vec![Op::Neon(1.0)]),
        ("comic book", vec![Op::ComicBook(1.0)]),
        ("comic book (half)", vec![Op::ComicBook(0.5)]),
        ("neon then comic", vec![Op::Neon(0.6), Op::ComicBook(0.9)]),
    ];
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
