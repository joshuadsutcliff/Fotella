//! Effects tabs 4 and 5, first batch: Vignette, Invert, Pixelate, Posterize.
//!
//! Real pixels throughout: kernels run over ramps and the Picasa fixture, the
//! sidecar is written and read back, and the tiled renderer is compared with
//! the contiguous one.

#[path = "support/picasa_parity.rs"]
mod picasa_parity;

use fotella_catalog::LosslessIni;
use fotella_core::MemoryGovernor;
use fotella_edit::{
    apply, read_record, render_linear_diagnostic, render_tiled, write_record, EditStack,
    FloatStack, Op, OpKind, RenderVersion, StackRecord, TileGeometry, Vignette,
};
use fotella_image::tiled::TiledImage;
use fotella_image::{pixelate_block, LinearImage};
use picasa_parity::{dmean, load_fixture, mad, render_fixture};

const TEST1_JPG: &str =
    "/Users/josh/PicasaToolchain/dossier-2026-11-11/editeval/work/22-softfocus/album/test1.jpg";
const PICASA_VIGNETTE_JPG: &str =
    "/Users/josh/PicasaToolchain/dossier-2026-11-11/editeval/picasa/27-vignette.jpg";
/// Picasa `Vignette=1,35,1.4,0,00000000` on test1.jpg: mean change per channel.
const PICASA_VIGNETTE: [f64; 3] = [-21.9, -21.6, -18.3];

fn stack(op: Op) -> EditStack {
    EditStack::from_ops([op]).unwrap().with_parity(true)
}

/// A 256 by 4 ramp: column `x` is grey `x` in all three channels.
fn ramp() -> (u32, u32, Vec<u8>) {
    let (w, h) = (256u32, 4u32);
    let mut rgba = Vec::new();
    for _ in 0..h {
        for x in 0..w {
            rgba.extend_from_slice(&[x as u8, (255 - x) as u8, (x as u8) / 2, 255]);
        }
    }
    (w, h, rgba)
}

fn distinct(rgba: &[u8], channel: usize) -> usize {
    let mut seen = [false; 256];
    for px in rgba.as_chunks::<4>().0 {
        seen[px[channel] as usize] = true;
    }
    seen.iter().filter(|s| **s).count()
}

#[test]
fn vignette_matches_picasa_on_the_full_size_photo() {
    let (Ok(src), Ok(want)) = (image::open(TEST1_JPG), image::open(PICASA_VIGNETTE_JPG)) else {
        eprintln!("the Picasa dossier images are not on this machine; skipped");
        return;
    };
    let (src, want) = (src.to_rgba8(), want.to_rgba8());
    let (w, h) = src.dimensions();
    assert_eq!((w, h), want.dimensions());
    let (_, _, got) = apply(
        &stack(Op::Vignette(Vignette::DEFAULT)),
        w,
        h,
        src.as_raw(),
        1,
    );
    let d = dmean(src.as_raw(), &got);
    let m = mad(want.as_raw(), &got);
    println!("full-size vignette: dmean {d:?} (Picasa {PICASA_VIGNETTE:?}), MAD {m:.3}");
    picasa_parity::assert_dmean_within(d, PICASA_VIGNETTE, 5.0);
    assert!(m <= 5.0, "MAD {m:.3} against Picasa's output");
}

#[test]
fn vignette_matches_picasa_on_the_fixture() {
    let src = load_fixture();
    let out = render_fixture(RenderVersion::V4, &[Op::Vignette(Vignette::DEFAULT)]);
    let d = dmean(&src, &out);
    println!("fixture vignette dmean {d:?}");
    picasa_parity::assert_dmean_within(d, PICASA_VIGNETTE, 5.0);
    // Every version renders it the same: an old stack cannot hold it.
    for version in [RenderVersion::V1, RenderVersion::V5] {
        assert_eq!(
            render_fixture(version, &[Op::Vignette(Vignette::DEFAULT)]),
            out,
            "{version:?}"
        );
    }
}

#[test]
fn vignette_darkens_the_corners_and_leaves_the_centre() {
    let (w, h) = (101u32, 77u32);
    let src: Vec<u8> = (0..w * h).flat_map(|_| [200u8, 150, 90, 255]).collect();
    let (_, _, out) = apply(&stack(Op::Vignette(Vignette::DEFAULT)), w, h, &src, 1);
    let at = |x: u32, y: u32| &out[((y * w + x) * 4) as usize..][..4];
    let centre = at(w / 2, h / 2);
    for c in 0..3 {
        assert!(
            (i32::from(centre[c]) - i32::from(src[c])).abs() <= 1,
            "centre channel {c}: {} vs {}",
            centre[c],
            src[c]
        );
    }
    for (x, y) in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)] {
        let corner = at(x, y);
        for c in 0..3 {
            assert!(
                corner[c] < centre[c] / 4,
                "corner ({x},{y}) channel {c}: {corner:?}"
            );
        }
        assert_eq!(corner[3], 255, "alpha is kept");
    }
    // Monotone along the horizontal midline outward.
    let mid = h / 2;
    let line: Vec<u8> = (w / 2..w).map(|x| at(x, mid)[1]).collect();
    assert!(line.windows(2).all(|p| p[0] >= p[1]), "{line:?}");
    // Amount zero is an exact no-op and is not stored; a colour edge fades to it.
    let none = Vignette::new(0.0, 0.41, [0, 0, 0]).unwrap();
    assert!(Op::Vignette(none).is_identity());
    let white = Vignette::new(1.0, 0.41, [255, 255, 255]).unwrap();
    let (_, _, out) = apply(&stack(Op::Vignette(white)), w, h, &src, 1);
    assert!(
        out[..3].iter().all(|v| *v >= 245),
        "the corner reaches the colour: {:?}",
        &out[..3]
    );
}

#[test]
fn invert_is_exactly_255_minus_p_and_twice_is_the_identity() {
    let (w, h, src) = ramp();
    let once = apply(&stack(Op::Invert(1.0)), w, h, &src, 1).2;
    for (s, o) in src.as_chunks::<4>().0.iter().zip(once.as_chunks::<4>().0) {
        for c in 0..3 {
            assert_eq!(o[c], 255 - s[c]);
        }
        assert_eq!(o[3], s[3]);
    }
    let twice = apply(&stack(Op::Invert(1.0)), w, h, &once, 1).2;
    assert_eq!(twice, src);
    // Half way leaves 127/128 everywhere on the ramp's grey channel; zero is stored as nothing.
    let half = apply(&stack(Op::Invert(0.5)), w, h, &src, 1).2;
    assert!(half
        .as_chunks::<4>()
        .0
        .iter()
        .all(|p| (126..=129).contains(&p[0])));
    assert!(Op::Invert(0.0).is_identity());
}

#[test]
fn pixelate_cells_are_constant_and_the_block_size_matches() {
    // 53 by 37 noise, so the right and bottom cells are clipped.
    let (w, h) = (53u32, 37u32);
    let src: Vec<u8> = (0..w * h)
        .flat_map(|i| {
            let n = i.wrapping_mul(2_654_435_761);
            [(n >> 8) as u8, (n >> 16) as u8, (n >> 24) as u8, 255]
        })
        .collect();
    let fraction = 0.2f32;
    let block = pixelate_block(fraction, w, h);
    assert_eq!(block, 11, "0.2 of the longer side (53)");
    let out = apply(&stack(Op::Pixelate(fraction)), w, h, &src, 1).2;
    let px = |x: u32, y: u32| &out[((y * w + x) * 4) as usize..][..4];
    let mut cells = std::collections::HashSet::new();
    for y in 0..h {
        for x in 0..w {
            let (bx, by) = (x / block * block, y / block * block);
            assert_eq!(
                px(x, y),
                px(bx, by),
                "pixel ({x},{y}) differs from its cell"
            );
            cells.insert(px(bx, by).to_vec());
        }
    }
    // 5 cells across (the last 9 wide) and 4 down (the last 4 high), all different.
    assert_eq!(cells.len(), 5 * 4);
    // The cell value is the mean: it lies within the cell's own range.
    for c in 0..3 {
        let cell: Vec<u8> = (0..block)
            .flat_map(|y| (0..block).map(move |x| (x, y)))
            .map(|(x, y)| src[((y * w + x) * 4) as usize + c])
            .collect();
        let v = px(0, 0)[c];
        assert!(v >= *cell.iter().min().unwrap() && v <= *cell.iter().max().unwrap());
    }
    // A one-pixel block and zero change nothing.
    assert_eq!(apply(&stack(Op::Pixelate(0.0)), w, h, &src, 1).2, src);
    assert_eq!(apply(&stack(Op::Pixelate(0.01)), w, h, &src, 1).2, src);
    assert!(Op::Pixelate(0.0).is_identity());
    // Row bands cannot give cells; the full-photo block follows the long side.
    assert_eq!(pixelate_block(0.02, 1024, 768), 20);
}

#[test]
fn posterize_keeps_at_most_levels_values_per_channel() {
    let (w, h, src) = ramp();
    for levels in [2u8, 3, 4, 8, 16, 64] {
        let out = apply(&stack(Op::Posterize(levels)), w, h, &src, 1).2;
        for channel in 0..3 {
            let n = distinct(&out, channel);
            assert!(
                n <= usize::from(levels),
                "levels {levels} channel {channel}: {n}"
            );
            // Channels 0 and 1 run the full range; channel 2 only half of it.
            let least = if channel == 2 {
                1
            } else {
                usize::from(levels) - 1
            };
            assert!(n >= least, "levels {levels} channel {channel}: {n}");
        }
        assert!(out.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
    }
    // Levels beyond range are refused; zero is off and is the identity.
    assert!(Op::Posterize(1).validate().is_err());
    assert!(Op::Posterize(0).validate().is_ok() && Op::Posterize(0).is_identity());
    assert_eq!(apply(&stack(Op::Posterize(0)), w, h, &src, 1).2, src);
    // The tile's default.
    assert!(!Op::Posterize(8).is_identity());
}

#[test]
fn the_four_ops_round_trip_through_the_sidecar() {
    let ops = [
        Op::Vignette(Vignette::new(0.8, 0.5, [10, 20, 30]).unwrap()),
        Op::Invert(1.0),
        Op::Pixelate(0.02),
        Op::Posterize(8),
    ];
    let stack = EditStack::from_ops(ops.clone()).unwrap().with_parity(true);
    let record = StackRecord::V1(stack);
    let mut ini = LosslessIni::parse("");
    write_record(&mut ini, "a.jpg", &record);
    let text = ini.to_string_lossless();
    for line in [
        "vignette=vignette(0.8,0.5,10,20,30)",
        "invert=1",
        "pixelate=0.02",
        "posterize=8",
    ] {
        assert!(text.contains(line), "{line} missing from {text}");
    }
    let back = read_record(&LosslessIni::parse(&text), "a.jpg").unwrap();
    assert_eq!(back, record);
    // Stored in canonical order, and each key parses back to its own kind.
    let StackRecord::V1(back) = back else {
        panic!()
    };
    assert_eq!(
        back.ops().iter().map(Op::kind).collect::<Vec<_>>(),
        [
            OpKind::Invert,
            OpKind::Posterize,
            OpKind::Pixelate,
            OpKind::Vignette
        ]
    );
    for kind in [
        OpKind::Invert,
        OpKind::Posterize,
        OpKind::Pixelate,
        OpKind::Vignette,
    ] {
        assert_eq!(OpKind::from_key(kind.key()), Some(kind));
    }
    // A hand-edited out-of-range value is refused, not clamped.
    for (kind, bad) in [
        (OpKind::Posterize, "1"),
        (OpKind::Posterize, "300"),
        (OpKind::Pixelate, "1.5"),
        (OpKind::Invert, "-1"),
        (OpKind::Vignette, "vignette(2,0.5,0,0,0)"),
        (OpKind::Vignette, "vignette(1,0.5,0,0)"),
    ] {
        assert!(Op::parse(kind, bad).is_err(), "{kind:?} {bad}");
    }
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
fn tiled_vignette_and_pixelate_equal_the_contiguous_render() {
    let source = gradient_source();
    let governor = MemoryGovernor::new(64 << 20).unwrap();
    // The halo of a tiled pixelate is its block side: 0.2 of 61 pixels is 12.
    let tiles = TileGeometry { edge: 16, halo: 12 };
    let cases = [
        ("vignette", Op::Vignette(Vignette::DEFAULT)),
        (
            "vignette (coloured)",
            Op::Vignette(Vignette::new(0.6, 0.2, [200, 40, 40]).unwrap()),
        ),
        ("pixelate", Op::Pixelate(0.2)),
        ("pixelate (block 5)", Op::Pixelate(0.08)),
        ("both", Op::Pixelate(0.15)),
    ];
    for (label, op) in cases {
        let ops = if label == "both" {
            vec![op, Op::Vignette(Vignette::DEFAULT)]
        } else {
            vec![op]
        };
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
