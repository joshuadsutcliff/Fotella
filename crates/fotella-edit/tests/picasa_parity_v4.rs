//! Render versions 4 and 5: the Picasa-parity twins of versions 1 and 3, and the
//! record plumbing for them.

#[path = "support/picasa_parity.rs"]
mod picasa_parity;

use fotella_catalog::LosslessIni;
use fotella_edit::{
    promote_v1_to_final_crop, read_record, read_stack, write_record, CropRect, EditError,
    EditStack, Op, RenderVersion, StackRecord, Tint,
};
use picasa_parity::{
    assert_dmean_within, dmean, fixture_dmean, load_fixture, mad, render_at, render_fixture,
    FIXTURE_H, FIXTURE_W,
};

/// Picasa `finetune2` shadows at 0.244211 on test1.jpg: mean change per channel.
const PICASA_SHADOWS: [f64; 3] = [-33.9, -33.7, -15.6];
const SHADOWS: f32 = 0.244211;

#[test]
fn shadows_v4_matches_picasa_direction_and_magnitude() {
    for version in [RenderVersion::V4, RenderVersion::V5] {
        let d = fixture_dmean(version, &[Op::Shadows(SHADOWS)]);
        assert!(d.iter().all(|v| *v < 0.0), "{version:?} must darken: {d:?}");
        assert_dmean_within(d, PICASA_SHADOWS, 5.0);
    }
}

#[test]
fn shadows_v1_v2_v3_output_is_unchanged_and_still_lifts() {
    // The version 1 to 3 kernels lift; the parity flag must not leak into them.
    for version in [RenderVersion::V1, RenderVersion::V2, RenderVersion::V3] {
        let d = fixture_dmean(version, &[Op::Shadows(SHADOWS)]);
        assert!(d.iter().all(|v| *v > 20.0), "{version:?} lifts: {d:?}");
    }
    let v2 = render_fixture(RenderVersion::V2, &[Op::Shadows(SHADOWS)]);
    let v3 = render_fixture(RenderVersion::V3, &[Op::Shadows(SHADOWS)]);
    assert_eq!(v2, v3, "v2 and v3 share the shadows kernel byte for byte");
    let v1 = render_fixture(RenderVersion::V1, &[Op::Shadows(SHADOWS)]);
    assert_ne!(
        v1,
        render_fixture(RenderVersion::V4, &[Op::Shadows(SHADOWS)])
    );
    assert_ne!(
        v3,
        render_fixture(RenderVersion::V5, &[Op::Shadows(SHADOWS)])
    );
}

#[test]
fn shadows_parity_negative_opens_zero_is_identity_and_other_ops_match() {
    let src = load_fixture();
    for version in [RenderVersion::V4, RenderVersion::V5] {
        let d = fixture_dmean(version, &[Op::Shadows(-0.3)]);
        assert!(d.iter().all(|v| *v > 0.0), "negative opens: {d:?}");
        assert_eq!(render_fixture(version, &[Op::Shadows(0.0)]), src);
    }
    // Ops other than Shadows are identical between a version and its twin.
    let ops = [Op::Exposure(0.4), Op::Saturation(1.3)];
    assert_eq!(
        render_fixture(RenderVersion::V1, &ops),
        render_fixture(RenderVersion::V4, &ops)
    );
    assert_eq!(
        render_fixture(RenderVersion::V3, &ops),
        render_fixture(RenderVersion::V5, &ops)
    );
}

#[test]
fn v4_sidecar_round_trips_and_writes_version_4() {
    let stack = EditStack::from_ops([Op::Shadows(SHADOWS), Op::Exposure(0.2)])
        .unwrap()
        .with_parity(true);
    let record = StackRecord::V1(stack);
    assert_eq!(record.render_version(), RenderVersion::V4);
    assert_eq!(record.schema_version(), 4);
    let mut ini = LosslessIni::parse("");
    write_record(&mut ini, "a.jpg", &record);
    let text = ini.to_string_lossless();
    assert!(text.contains("schema_version=4"), "{text}");
    assert!(text.contains("render_version=4"), "{text}");
    let back = read_record(&LosslessIni::parse(&text), "a.jpg").unwrap();
    assert_eq!(back, record);
    assert_eq!(back.render_version(), RenderVersion::V4);
    // The byte loader reads a v4 record too: it is a byte record.
    assert!(read_stack(&LosslessIni::parse(&text), "a.jpg")
        .unwrap()
        .parity());
    // A plain version 1 record writes no keys and stays version 1.
    let v1 = StackRecord::V1(EditStack::from_ops([Op::Exposure(0.2)]).unwrap());
    let mut ini = LosslessIni::parse("");
    write_record(&mut ini, "a.jpg", &v1);
    assert!(!ini.to_string_lossless().contains("render_version"));
}

#[test]
fn v5_sidecar_round_trips_and_writes_version_5() {
    let v4 = EditStack::from_ops([Op::Shadows(SHADOWS)])
        .unwrap()
        .with_parity(true);
    let record = promote_v1_to_final_crop(&v4, 64, 48).unwrap();
    assert_eq!(record.render_version(), RenderVersion::V5);
    assert_eq!(record.schema_version(), 5);
    let mut ini = LosslessIni::parse("");
    write_record(&mut ini, "a.jpg", &record);
    let text = ini.to_string_lossless();
    assert!(text.contains("schema_version=5") && text.contains("render_version=5"));
    let back = read_record(&LosslessIni::parse(&text), "a.jpg").unwrap();
    assert_eq!(back, record);
    assert!(matches!(
        read_stack(&LosslessIni::parse(&text), "a.jpg"),
        Err(EditError::WrongRenderVersion { .. })
    ));
}

fn retouch() -> Op {
    let patch = fotella_edit::Patch::new([0.5, 0.5], [0.2, 0.2], 0.05, 0.02, 1.0).unwrap();
    Op::Retouch(fotella_edit::RetouchStack::from_patches(vec![patch]).unwrap())
}

#[test]
fn v4_holds_and_renders_retouch_v5_refuses_it() {
    assert!(fotella_edit::op_capable(
        RenderVersion::V4,
        fotella_edit::OpKind::Retouch
    ));
    assert!(!fotella_edit::op_capable(
        RenderVersion::V5,
        fotella_edit::OpKind::Retouch
    ));
    // Version 4 renders the same pixels as version 1 for a Retouch stack.
    let ops = [retouch()];
    assert_eq!(
        render_fixture(RenderVersion::V4, &ops),
        render_fixture(RenderVersion::V1, &ops)
    );
    // Promotion of a v4 stack that holds Retouch is refused, as v1 to v3 is.
    let v4 = EditStack::from_ops(ops).unwrap().with_parity(true);
    assert!(matches!(
        promote_v1_to_final_crop(&v4, 64, 48),
        Err(EditError::NotInRenderVersion { .. })
    ));
}

#[test]
fn promotion_keeps_the_kernel_family() {
    let crop = Op::Crop(CropRect {
        x: 0.1,
        y: 0.1,
        w: 0.8,
        h: 0.8,
    });
    // Old version 1 Shadows(+0.3) lifts; after straighten + crop promotion it
    // goes to version 3 and still lifts.
    let v1 = EditStack::from_ops([Op::Shadows(0.3)]).unwrap();
    let mut ini = LosslessIni::parse("");
    write_record(&mut ini, "a.jpg", &StackRecord::V1(v1));
    let loaded = read_record(&ini, "a.jpg").unwrap();
    let StackRecord::V1(old) = loaded else {
        panic!("v1")
    };
    assert!(!old.parity());
    let mut old = old;
    old.set(Op::Straighten(2.0)).unwrap();
    old.set(crop.clone()).unwrap();
    let promoted = promote_v1_to_final_crop(&old, 256, 192).unwrap();
    assert_eq!(promoted.render_version(), RenderVersion::V3);
    let src = load_fixture();
    let (w, h, out) = match fotella_edit::render(&promoted, 256, 192, &src, 1).unwrap() {
        fotella_edit::Rendered::Float(img) => (img.width(), img.height(), img.to_srgb8()),
        _ => panic!("float"),
    };
    // Compare to the same geometry without Shadows: shadows lifts, never darkens.
    let plain = EditStack::from_ops([Op::Straighten(2.0), crop]).unwrap();
    let plain = promote_v1_to_final_crop(&plain, 256, 192).unwrap();
    let fotella_edit::Rendered::Float(base) =
        fotella_edit::render(&plain, 256, 192, &src, 1).unwrap()
    else {
        panic!()
    };
    let base = base.to_srgb8();
    assert_eq!((w * h * 4) as usize, base.len());
    let lift: f64 = out
        .iter()
        .zip(&base)
        .map(|(a, b)| *a as f64 - *b as f64)
        .sum::<f64>()
        / out.len() as f64;
    assert!(
        lift > 5.0,
        "promoted v1 shadows must still lift, mean {lift}"
    );
}

#[test]
fn unknown_version_6_is_still_refused() {
    let ini = LosslessIni::parse(
        "[fotella.edit:a.jpg]\nschema_version=6\nrender_version=6\nexposure=0.5\n",
    );
    assert!(matches!(
        read_record(&ini, "a.jpg"),
        Err(EditError::UnsupportedVersion { .. })
    ));
}

#[test]
fn v3_sidecar_still_reads_as_v3_and_rewrites_as_v3() {
    let ini = LosslessIni::parse(
        "[fotella.edit:a.jpg]\nschema_version=3\nrender_version=3\nshadows=0.244211\n",
    );
    let rec = read_record(&ini, "a.jpg").unwrap();
    assert_eq!(rec.render_version(), RenderVersion::V3);
    let mut out = LosslessIni::parse("");
    write_record(&mut out, "a.jpg", &rec);
    assert!(out.to_string_lossless().contains("render_version=3"));
}

#[test]
fn shadows_parity_matches_the_fitted_black_point_curve() {
    // The fitted black point is e' = max(0, (e - b) / (1 - b)) in sRGB bytes.
    let src = load_fixture();
    let out = render_fixture(RenderVersion::V4, &[Op::Shadows(SHADOWS)]);
    let b = SHADOWS as f64;
    let mut want = src.clone();
    for px in want.as_chunks_mut::<4>().0 {
        for c in px.iter_mut().take(3) {
            let e = *c as f64 / 255.0;
            *c = (((e - b) / (1.0 - b)).max(0.0) * 255.0).round() as u8;
        }
    }
    assert!(mad(&out, &want) < 1.0, "mad {}", mad(&out, &want));
}

/// Picasa `finetune2` highlights at 0.244211 on test1.jpg: mean change per channel.
const PICASA_HIGHLIGHTS: [f64; 3] = [19.1, 18.6, 14.1];
const HIGHLIGHTS: f32 = 0.244211;

#[test]
fn highlights_v4_matches_picasa_direction_and_magnitude() {
    for version in [RenderVersion::V4, RenderVersion::V5] {
        let d = fixture_dmean(version, &[Op::Highlights(HIGHLIGHTS)]);
        assert!(
            d.iter().all(|v| *v > 10.0),
            "{version:?} must brighten: {d:?}"
        );
        assert_dmean_within(d, PICASA_HIGHLIGHTS, 5.0);
    }
}

#[test]
fn highlights_v1_v2_v3_output_is_unchanged() {
    // The version 1 to 3 kernel barely moves a dark landscape; the parity flag
    // must not leak into it.
    for version in [RenderVersion::V1, RenderVersion::V2, RenderVersion::V3] {
        let d = fixture_dmean(version, &[Op::Highlights(HIGHLIGHTS)]);
        assert!(
            d.iter().all(|v| (0.0..3.0).contains(v)),
            "{version:?}: {d:?}"
        );
    }
    // The old kernel's exact output, pinned: per-pixel luminance-masked maths.
    let src = load_fixture();
    let v1 = render_fixture(RenderVersion::V1, &[Op::Highlights(HIGHLIGHTS)]);
    let mut want = src.clone();
    fotella_image::ops::highlights(&mut want, HIGHLIGHTS);
    assert_eq!(v1, want, "v1 is the unchanged byte kernel");
    let v2 = render_fixture(RenderVersion::V2, &[Op::Highlights(HIGHLIGHTS)]);
    let v3 = render_fixture(RenderVersion::V3, &[Op::Highlights(HIGHLIGHTS)]);
    assert_eq!(
        v2, v3,
        "v2 and v3 share the highlights kernel byte for byte"
    );
    assert_ne!(
        v1,
        render_fixture(RenderVersion::V4, &[Op::Highlights(HIGHLIGHTS)])
    );
    assert_ne!(
        v3,
        render_fixture(RenderVersion::V5, &[Op::Highlights(HIGHLIGHTS)])
    );
}

#[test]
fn highlights_parity_negative_darkens_zero_is_identity_and_follows_the_white_point_curve() {
    let src = load_fixture();
    for version in [RenderVersion::V4, RenderVersion::V5] {
        let d = fixture_dmean(version, &[Op::Highlights(-0.5)]);
        assert!(d.iter().all(|v| *v <= 0.0), "negative darkens: {d:?}");
        assert_eq!(render_fixture(version, &[Op::Highlights(0.0)]), src);
    }
    // The fitted white point is e' = min(1, e / (1 - a)) in sRGB bytes.
    let out = render_fixture(RenderVersion::V4, &[Op::Highlights(HIGHLIGHTS)]);
    let a = HIGHLIGHTS as f64;
    let mut want = src.clone();
    for px in want.as_chunks_mut::<4>().0 {
        for c in px.iter_mut().take(3) {
            *c = (((*c as f64 / 255.0) / (1.0 - a)).min(1.0) * 255.0).round() as u8;
        }
    }
    assert!(mad(&out, &want) < 1.0, "mad {}", mad(&out, &want));
}

/// Picasa `fill=1,0.514019` on test1.jpg: mean change per channel.
const PICASA_FILL_LIGHT: [f64; 3] = [38.5, 37.8, 21.9];
/// What the slider stores: the sidecar rounds fill light to 2 decimals.
const FILL_LIGHT: f32 = 0.51;

#[test]
fn fill_light_v4_matches_picasa() {
    for version in [RenderVersion::V4, RenderVersion::V5] {
        let d = fixture_dmean(version, &[Op::FillLight(FILL_LIGHT)]);
        assert!(
            d.iter().all(|v| *v > 15.0),
            "{version:?} must lift strongly: {d:?}"
        );
        assert_dmean_within(d, PICASA_FILL_LIGHT, 5.0);
    }
    // Zero is an exact no-op.
    let src = load_fixture();
    assert_eq!(
        render_fixture(RenderVersion::V4, &[Op::FillLight(0.0)]),
        src
    );
}

#[test]
fn fill_light_v1_v2_v3_output_is_unchanged() {
    let src = load_fixture();
    let mut want = src.clone();
    fotella_image::ops::fill_light(&mut want, FILL_LIGHT);
    for version in [RenderVersion::V1, RenderVersion::V2, RenderVersion::V3] {
        let d = fixture_dmean(version, &[Op::FillLight(FILL_LIGHT)]);
        assert!(
            d.iter().all(|v| (5.0..35.0).contains(v)),
            "{version:?}: {d:?}"
        );
    }
    assert_eq!(
        render_fixture(RenderVersion::V1, &[Op::FillLight(FILL_LIGHT)]),
        want,
        "v1 is the unchanged byte kernel"
    );
    assert_eq!(
        render_fixture(RenderVersion::V2, &[Op::FillLight(FILL_LIGHT)]),
        render_fixture(RenderVersion::V3, &[Op::FillLight(FILL_LIGHT)]),
    );
    assert_ne!(
        want,
        render_fixture(RenderVersion::V4, &[Op::FillLight(FILL_LIGHT)])
    );
}

/// Picasa straighten (tilt 5.85 degrees counter-clockwise) on test1.jpg: mean
/// change per channel. Fotella stores counter-clockwise as a negative angle.
const PICASA_STRAIGHTEN: [f64; 3] = [-7.34, -7.81, -8.68];
const STRAIGHTEN: f32 = -5.85;

fn corner_pixels(buf: &[u8], w: u32, h: u32) -> [[u8; 4]; 4] {
    let at = |x: u32, y: u32| {
        let i = ((y * w + x) * 4) as usize;
        [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
    };
    [at(0, 0), at(w - 1, 0), at(0, h - 1), at(w - 1, h - 1)]
}

#[test]
fn straighten_v4_v5_keep_the_size_fill_the_corners_and_match_picasa() {
    let src = load_fixture();
    for version in [RenderVersion::V4, RenderVersion::V5] {
        let (w, h, out) = render_at(
            version,
            &[Op::Straighten(STRAIGHTEN)],
            FIXTURE_W,
            FIXTURE_H,
            &src,
        );
        assert_eq!((w, h), (FIXTURE_W, FIXTURE_H), "{version:?} keeps the size");
        for (i, px) in corner_pixels(&out, w, h).iter().enumerate() {
            assert_eq!(px[3], 255, "{version:?} corner {i} is opaque: {px:?}");
        }
        assert!(
            out.as_chunks::<4>().0.iter().all(|p| p[3] == 255),
            "{version:?}: no transparent pixel anywhere"
        );
        assert_dmean_within(dmean(&src, &out), PICASA_STRAIGHTEN, 5.0);
    }
    // The twins share the geometry, one through bytes and one through float.
    let v4 = render_fixture(RenderVersion::V4, &[Op::Straighten(STRAIGHTEN)]);
    let v5 = render_fixture(RenderVersion::V5, &[Op::Straighten(STRAIGHTEN)]);
    assert!(mad(&v4, &v5) < 1.5, "v4 against v5 mad {}", mad(&v4, &v5));
}

#[test]
fn straighten_rotates_counter_clockwise_for_a_negative_angle() {
    // A bright vertical bar in a dark frame: tilting counter-clockwise (the
    // right side of the picture goes up) moves the bar's top left and its
    // bottom right.
    let (w, h) = (64u32, 48u32);
    let mut src = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            let on = (28..36).contains(&x);
            src[i..i + 4].copy_from_slice(&[if on { 255 } else { 20 }, 20, 20, 255]);
        }
    }
    let (_, _, out) = render_at(RenderVersion::V4, &[Op::Straighten(-10.0)], w, h, &src);
    let centre_of_bar = |y: u32| {
        let (mut sum, mut n) = (0.0, 0.0);
        for x in 0..w {
            let v = out[((y * w + x) * 4) as usize] as f64 - 20.0;
            sum += v * x as f64;
            n += v;
        }
        sum / n
    };
    assert!(
        centre_of_bar(h - 3) > centre_of_bar(2) + 3.0,
        "negative angle rotates counter-clockwise: top {} bottom {}",
        centre_of_bar(2),
        centre_of_bar(h - 3)
    );
}

#[test]
fn straighten_v1_v2_v3_still_grow_the_canvas() {
    let src = load_fixture();
    let want = fotella_image::float::geometry::straighten_size(FIXTURE_W, FIXTURE_H, STRAIGHTEN);
    assert!(want.0 > FIXTURE_W && want.1 > FIXTURE_H);
    for version in [RenderVersion::V1, RenderVersion::V2, RenderVersion::V3] {
        let (w, h, out) = render_at(
            version,
            &[Op::Straighten(STRAIGHTEN)],
            FIXTURE_W,
            FIXTURE_H,
            &src,
        );
        assert_eq!((w, h), want, "{version:?} keeps the bounding-box canvas");
        assert_eq!(out[3], 0, "{version:?} leaves the corner transparent");
    }
}

#[test]
fn crop_and_straighten_compose_in_v4_and_after_promotion_to_v5() {
    let src = load_fixture();
    let crop = Op::Crop(CropRect {
        x: 0.1,
        y: 0.1,
        w: 0.8,
        h: 0.8,
    });
    let stack = EditStack::from_ops([crop.clone(), Op::Straighten(STRAIGHTEN)])
        .unwrap()
        .with_parity(true);
    // Version 4 crops, then straightens the cropped frame: it keeps the crop's
    // size and fills it.
    let (w4, h4, v4) = render_at(
        RenderVersion::V4,
        &[crop.clone(), Op::Straighten(STRAIGHTEN)],
        FIXTURE_W,
        FIXTURE_H,
        &src,
    );
    assert_eq!((w4, h4), (205, 154));
    assert!(v4.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
    // Promotion straightens the whole frame, then crops the straightened
    // frame by the mapped rectangle: still opaque everywhere.
    let promoted = promote_v1_to_final_crop(&stack, FIXTURE_W, FIXTURE_H).unwrap();
    assert_eq!(promoted.render_version(), RenderVersion::V5);
    let fotella_edit::Rendered::Float(img) =
        fotella_edit::render(&promoted, FIXTURE_W, FIXTURE_H, &src, 1).unwrap()
    else {
        panic!("float")
    };
    let v5 = img.to_srgb8();
    let (w5, h5) = (img.width(), img.height());
    assert_eq!((w5, h5), (w4, h4), "the crop keeps its size");
    assert!(
        v5.as_chunks::<4>().0.iter().all(|p| p[3] == 255),
        "no transparent pixel after promotion"
    );
    // The promoted crop keeps its size and follows the rotated centre, so it
    // shows the same scene as the version 4 render (the photo is bright at the
    // top, dark below).
    let mean = |b: &[u8]| {
        let n = (b.len() / 4) as f64;
        (0..3)
            .map(|c| {
                b.as_chunks::<4>()
                    .0
                    .iter()
                    .map(|p| p[c] as f64)
                    .sum::<f64>()
                    / n
            })
            .collect::<Vec<_>>()
    };
    for (a, b) in mean(&v4).iter().zip(mean(&v5)) {
        assert!((a - b).abs() < 3.0, "mean {a} vs {b}");
    }
    // A bounding-box (version 3) promotion of the same stack is unchanged.
    let plain = EditStack::from_ops([crop, Op::Straighten(STRAIGHTEN)]).unwrap();
    let v3 = promote_v1_to_final_crop(&plain, FIXTURE_W, FIXTURE_H).unwrap();
    assert_eq!(v3.render_version(), RenderVersion::V3);
}

/// Picasa `PicnikTint=1,0.000000,0080cfff` on test1.jpg: mean change per channel. The stored
/// hex is AARRGGBB, so the colour is (0x80, 0xcf, 0xff).
const PICASA_TINT: [f64; 3] = [-43.7, 11.5, 73.6];
const TINT_COLOUR: [u8; 3] = [0x80, 0xcf, 0xff];

fn tint_op() -> Op {
    Op::Tint(Tint::new(TINT_COLOUR, 1.0).unwrap())
}

#[test]
fn tint_v4_matches_picasa() {
    for version in [RenderVersion::V4, RenderVersion::V5] {
        let d = fixture_dmean(version, &[tint_op()]);
        assert!(d[0] < -20.0, "{version:?}: red must fall: {d:?}");
        assert!(d[2] > 50.0, "{version:?}: blue must rise: {d:?}");
        assert_dmean_within(d, PICASA_TINT, 5.0);
    }
}

#[test]
fn tint_v1_v2_v3_output_is_unchanged() {
    // The version 1 to 3 kernel washes toward white, so blue stays well short of
    // Picasa's rise. The parity flag must not leak into it.
    let src = load_fixture();
    let v1 = render_fixture(RenderVersion::V1, &[tint_op()]);
    let mut want = src.clone();
    fotella_image::ops::tint(&mut want, TINT_COLOUR, 1.0);
    assert_eq!(v1, want, "v1 is the unchanged byte kernel");
    for version in [RenderVersion::V1, RenderVersion::V2, RenderVersion::V3] {
        let d = fixture_dmean(version, &[tint_op()]);
        assert!(
            d[2] < PICASA_TINT[2] - 10.0,
            "{version:?} keeps the old wash: {d:?}"
        );
    }
    let v2 = render_fixture(RenderVersion::V2, &[tint_op()]);
    let v3 = render_fixture(RenderVersion::V3, &[tint_op()]);
    assert_eq!(v2, v3, "v2 and v3 share the tint kernel byte for byte");
    assert_ne!(v1, render_fixture(RenderVersion::V4, &[tint_op()]));
    assert_ne!(v3, render_fixture(RenderVersion::V5, &[tint_op()]));
}

/// Picasa 3's Auto Color matrix (Picasa3.exe 0x90eda0) renders only in the
/// parity versions: v4 (bytes) and v5 (float) give the same bytes, and v1 to v3
/// keep the Bradford kernel.
#[test]
fn neutral_balance_renders_picasa_cone_gains_in_v4_and_v5_only() {
    use fotella_edit::NeutralBalance;
    // Gains the estimator stores for a white of (110, 128, 148).
    let op = Op::NeutralBalance(NeutralBalance {
        l: 1.0887,
        m: 0.9867,
        s: 0.8721,
    });
    let src = load_fixture();
    let v1 = render_fixture(RenderVersion::V1, std::slice::from_ref(&op));
    let mut want = src.clone();
    fotella_image::neutral_balance(
        &mut want,
        NeutralBalance {
            l: 1.0887,
            m: 0.9867,
            s: 0.8721,
        },
    );
    assert_eq!(v1, want, "v1 is the unchanged Bradford byte kernel");
    let v4 = render_fixture(RenderVersion::V4, std::slice::from_ref(&op));
    let v5 = render_fixture(RenderVersion::V5, std::slice::from_ref(&op));
    assert_ne!(v1, v4);
    let worst = v4
        .iter()
        .zip(&v5)
        .map(|(a, b)| (i32::from(*a) - i32::from(*b)).abs())
        .max()
        .unwrap();
    assert!(worst <= 1, "v4 and v5 agree within one code: {worst}");
    let v2 = render_fixture(RenderVersion::V2, std::slice::from_ref(&op));
    let v3 = render_fixture(RenderVersion::V3, std::slice::from_ref(&op));
    assert_eq!(v2, v3);
    assert_ne!(v3, v5);
}

#[test]
fn tint_parity_zero_amount_is_identity_and_amount_blends() {
    let src = load_fixture();
    let zero = Op::Tint(Tint::identity(TINT_COLOUR));
    assert_eq!(render_fixture(RenderVersion::V4, &[zero]), src);
    let half = Op::Tint(Tint::new(TINT_COLOUR, 0.5).unwrap());
    let d = fixture_dmean(RenderVersion::V4, &[half]);
    let full = fixture_dmean(RenderVersion::V4, &[tint_op()]);
    for c in 0..3 {
        assert!(d[c].abs() < full[c].abs(), "half is weaker: {d:?} {full:?}");
    }
}

/// Picasa `sepia=1` (one click) on test1.jpg: mean change per channel.
const PICASA_SEPIA: [f64; 3] = [36.9, 24.2, 29.7];

fn sepia_op() -> Op {
    Op::Sepia(1.0)
}

#[test]
fn sepia_v4_matches_picasa() {
    for version in [RenderVersion::V4, RenderVersion::V5] {
        let d = fixture_dmean(version, &[sepia_op()]);
        assert!(
            d.iter().all(|v| *v > 15.0),
            "{version:?}: all three channels must lift: {d:?}"
        );
        assert_dmean_within(d, PICASA_SEPIA, 5.0);
    }
}

#[test]
fn sepia_v1_v2_v3_output_is_unchanged() {
    let src = load_fixture();
    let v1 = render_fixture(RenderVersion::V1, &[sepia_op()]);
    let mut want = src.clone();
    fotella_image::ops::sepia(&mut want, 1.0);
    assert_eq!(v1, want, "v1 is the unchanged byte kernel");
    for version in [RenderVersion::V1, RenderVersion::V2, RenderVersion::V3] {
        let d = fixture_dmean(version, &[sepia_op()]);
        assert!(
            d[1] < 10.0 && d[2] < 10.0,
            "{version:?} keeps the red-only duotone: {d:?}"
        );
    }
    let v2 = render_fixture(RenderVersion::V2, &[sepia_op()]);
    let v3 = render_fixture(RenderVersion::V3, &[sepia_op()]);
    assert_eq!(v2, v3, "v2 and v3 share the sepia kernel byte for byte");
    assert_ne!(v1, render_fixture(RenderVersion::V4, &[sepia_op()]));
    assert_ne!(v3, render_fixture(RenderVersion::V5, &[sepia_op()]));
}

#[test]
fn sepia_parity_zero_amount_is_identity_and_amount_blends() {
    let src = load_fixture();
    assert_eq!(render_fixture(RenderVersion::V4, &[Op::Sepia(0.0)]), src);
    let d = fixture_dmean(RenderVersion::V4, &[Op::Sepia(0.5)]);
    let full = fixture_dmean(RenderVersion::V4, &[sepia_op()]);
    for c in 0..3 {
        assert!(d[c].abs() < full[c].abs(), "half is weaker: {d:?} {full:?}");
    }
}

/// Picasa `finetune2=1,0,0,0,00000000,1.000000` (colour temperature slider at 1.0)
/// on test1.jpg: mean change per channel.
const PICASA_COLORTEMP: [f64; 3] = [3.8, -0.3, -8.8];

#[test]
fn color_temperature_v4_matches_picasa() {
    for version in [RenderVersion::V4, RenderVersion::V5] {
        let d = fixture_dmean(version, &[Op::ColorTemperature(1.0)]);
        assert!(d[0] > 0.0 && d[2] < -4.0, "{version:?}: warm shift: {d:?}");
        assert_dmean_within(d, PICASA_COLORTEMP, 5.0);
    }
}

#[test]
fn color_temperature_v1_v2_v3_output_is_unchanged() {
    let src = load_fixture();
    let v1 = render_fixture(RenderVersion::V1, &[Op::ColorTemperature(1.0)]);
    let mut want = src.clone();
    fotella_image::ops::color_temperature(&mut want, 1.0);
    assert_eq!(v1, want, "v1 is the unchanged byte kernel");
    for version in [RenderVersion::V1, RenderVersion::V2, RenderVersion::V3] {
        let d = fixture_dmean(version, &[Op::ColorTemperature(1.0)]);
        assert!(
            d[2] < -12.0,
            "{version:?} keeps the full-strength shift: {d:?}"
        );
    }
    let v2 = render_fixture(RenderVersion::V2, &[Op::ColorTemperature(1.0)]);
    let v3 = render_fixture(RenderVersion::V3, &[Op::ColorTemperature(1.0)]);
    assert_eq!(v2, v3, "v2 and v3 share the kernel byte for byte");
    assert_ne!(
        v1,
        render_fixture(RenderVersion::V4, &[Op::ColorTemperature(1.0)])
    );
    assert_ne!(
        v3,
        render_fixture(RenderVersion::V5, &[Op::ColorTemperature(1.0)])
    );
}

#[test]
fn color_temperature_parity_zero_is_identity_and_cool_side_cools() {
    let src = load_fixture();
    for version in [RenderVersion::V4, RenderVersion::V5] {
        assert_eq!(render_fixture(version, &[Op::ColorTemperature(0.0)]), src);
        // The negative side cools: red falls, blue rises.
        let d = fixture_dmean(version, &[Op::ColorTemperature(-1.0)]);
        assert!(d[0] < 0.0 && d[2] > 0.0, "{version:?}: cool shift: {d:?}");
    }
}

#[test]
fn color_temperature_v4_render_is_the_parity_kernel_exactly() {
    // Test 1: the V4 render of Op::ColorTemperature(1.0) is the byte parity kernel.
    let src = load_fixture();
    let out = render_fixture(RenderVersion::V4, &[Op::ColorTemperature(1.0)]);
    let mut want = src.clone();
    fotella_image::ops::color_temperature_with(&mut want, 1.0, true);
    assert_eq!(out, want);
    assert_eq!(mad(&out, &want), 0.0);
}

#[test]
fn color_temperature_parity_has_picasas_step_next_to_zero() {
    // Test 3. Picasa 3.9 finetune2 colour temperature: exact 0 is a no-op, but
    // +0.01 and -0.01 are pixel-identical to each other on every fixture and
    // both differ from no edit (test1 dmean [-1.65, +0.13, -0.79]). So the
    // kernel is NOT continuous at zero, and render(+-1e-4) is one step, not
    // render(0). This replaces the earlier "render(0) == render(+-1e-4)" clause,
    // which the measurement contradicts. Evidence: PicasaToolchain
    // dossier-2026-11-11/editeval/retest-2026-11-15/closeout-refs-2026-11-16/
    // RESULTS.md (section 2) and ss-ct-measure.out ("CT +0.01 vs -0.01").
    let src = load_fixture();
    for version in [RenderVersion::V4, RenderVersion::V5] {
        let plus = render_fixture(version, &[Op::ColorTemperature(1e-4)]);
        let minus = render_fixture(version, &[Op::ColorTemperature(-1e-4)]);
        assert_eq!(
            plus, minus,
            "{version:?}: the step is the same for both signs"
        );
        assert_ne!(plus, src, "{version:?}: a tiny nonzero value is the step");
        let d = dmean(&src, &plus);
        assert!(d[0] < -0.5 && d[2] < -0.3, "{version:?}: step {d:?}");
    }
}

const RAMP_CSV: &str = include_str!("fixtures/picasa_parity/ramp_picasa_levels.csv");
const RAMP_PATCH_COLOURS: [[u8; 3]; 6] = [
    [1, 0, 0],
    [0, 1, 0],
    [0, 0, 1],
    [0, 1, 1],
    [1, 0, 1],
    [1, 1, 0],
];

/// Grey levels (level, mean RGB) and patch mean RGBs for one condition.
type RampReference = (Vec<(u8, [f64; 3])>, Vec<[f64; 3]>);

/// Picasa per-level means for one condition: grey levels and 18 patches.
fn ramp_reference(cond: &str) -> RampReference {
    let (mut grey, mut patches) = (Vec::new(), Vec::new());
    for line in RAMP_CSV.lines().filter(|l| !l.starts_with('#')) {
        let f: Vec<&str> = line.split(',').collect();
        if f[0] != cond {
            continue;
        }
        let rgb = [f[3], f[4], f[5]].map(|v| v.parse::<f64>().unwrap());
        if f[1] == "g" {
            grey.push((f[2].parse().unwrap(), rgb));
        } else {
            patches.push(rgb);
        }
    }
    assert_eq!((grey.len(), patches.len()), (65, 18), "{cond}");
    (grey, patches)
}

/// The synthetic ramp's inputs: the sampled grey levels, then the 18 patches
/// (R, G, B, C, M, Y at 64, 128 and 255), one pixel each, as RGBA8.
fn ramp_input(levels: &[u8]) -> Vec<u8> {
    let mut px = Vec::new();
    for l in levels {
        px.extend([*l, *l, *l, 255]);
    }
    for c in RAMP_PATCH_COLOURS {
        for lv in [64u8, 128, 255] {
            px.extend([c[0] * lv, c[1] * lv, c[2] * lv, 255]);
        }
    }
    px
}

/// Tests 4: Picasa-referenced bounds on the synthetic ramp (a grey ramp plus
/// colour patches; no personal photo). Reference: Picasa 3.9 finetune2 exports
/// of ramp.jpg, per-level means in fixtures/picasa_parity/ramp_picasa_levels.csv
/// (source: PicasaToolchain dossier-2026-11-11/editeval/retest-2026-11-15/
/// closeout-refs-2026-11-16/, RESULTS.md and picasa/ramp__*.jpg). Bounds are the
/// measured fit residual of the shipped kernel plus a margin, frozen. The
/// cool side (t <= -0.01) is an encoded affine map since round 2, which fits
/// Picasa's cross-channel coupling; its rows were tightened from (6.0, 10.5,
/// 50.0) at t = -1 to the measured residual plus a margin.
///
/// Per row: condition, op, max |per-channel mean error| over the grey ramp, max
/// |per-channel mean error| in each of 8 bands of 32 levels, max |error| of any
/// patch channel.
const RAMP_BOUNDS: [(&str, f32, f64, f64, f64); 10] = [
    ("ct-1.00", -1.0, 1.0, 3.5, 6.5),
    ("ct-0.50", -0.5, 1.0, 2.5, 4.5),
    ("ct-0.25", -0.25, 1.0, 2.0, 2.5),
    ("ct+0.01", 0.01, 1.5, 2.5, 4.5),
    ("ct+0.25", 0.25, 1.5, 2.5, 4.5),
    ("ct+0.50", 0.5, 1.75, 2.5, 8.5),
    ("ct+1.00", 1.0, 1.5, 3.0, 10.5),
    ("sh+0.25", 0.25, 1.5, 1.5, 4.0),
    ("sh+0.48", 0.48, 1.5, 1.5, 4.0),
    ("sh+0.75", 0.75, 1.5, 1.5, 6.5),
];

#[test]
fn parity_ramp_stays_within_the_picasa_measured_bounds() {
    for (cond, value, grey_bound, band_bound, patch_bound) in RAMP_BOUNDS {
        let op = if cond.starts_with("ct") {
            Op::ColorTemperature(value)
        } else {
            Op::Shadows(value)
        };
        let (grey, patches) = ramp_reference(cond);
        let levels: Vec<u8> = grey.iter().map(|(l, _)| *l).collect();
        let input = ramp_input(&levels);
        let n = (levels.len() + patches.len()) as u32;
        for version in [RenderVersion::V4, RenderVersion::V5] {
            let (_, _, out) = render_at(version, std::slice::from_ref(&op), n, 1, &input);
            let err = |i: usize, want: [f64; 3]| -> [f64; 3] {
                [0, 1, 2].map(|c| out[i * 4 + c] as f64 - want[c])
            };
            let mut mean = [0.0f64; 3];
            let mut bands = [[0.0f64; 3]; 8];
            let mut counts = [0.0f64; 8];
            for (i, (l, want)) in grey.iter().enumerate() {
                let e = err(i, *want);
                let band = (*l as usize / 32).min(7);
                counts[band] += 1.0;
                for c in 0..3 {
                    mean[c] += e[c] / grey.len() as f64;
                    bands[band][c] += e[c];
                }
            }
            let worst_band = (0..8)
                .flat_map(|b| (0..3).map(move |c| (b, c)))
                .map(|(b, c)| (bands[b][c] / counts[b]).abs())
                .fold(0.0, f64::max);
            let worst_patch = (0..patches.len())
                .flat_map(|i| err(grey.len() + i, patches[i]))
                .map(f64::abs)
                .fold(0.0, f64::max);
            eprintln!(
                "{version:?} {cond}: grey mean error {mean:?}, worst band {worst_band:.2}, worst patch {worst_patch:.2}"
            );
            for c in 0..3 {
                assert!(
                    mean[c].abs() <= grey_bound,
                    "{version:?} {cond}: grey mean error {mean:?} over {grey_bound}"
                );
                for b in 0..8 {
                    let m = bands[b][c] / counts[b];
                    assert!(
                        m.abs() <= band_bound,
                        "{version:?} {cond}: band {b} channel {c} mean error {m} over {band_bound}"
                    );
                }
            }
            for (i, want) in patches.iter().enumerate() {
                let e = err(grey.len() + i, *want);
                assert!(
                    e.iter().all(|v| v.abs() <= patch_bound),
                    "{version:?} {cond}: patch {i} error {e:?} over {patch_bound}"
                );
            }
        }
    }
}

#[test]
fn color_temperature_cool_end_mixes_channels_like_picasa() {
    // Picasa's t = -1 ramp export (fixtures/picasa_parity/ramp_picasa_levels.csv):
    // pure green 128 gains blue (about 19), pure blue 128 gains green (about 11),
    // and pure red keeps more red than grey does (red 255 -> about 205, grey
    // 255 -> about 155). A diagonal gain gives 0 cross terms and the grey ratio.
    let (grey, patches) = ramp_reference("ct-1.00");
    let levels: Vec<u8> = grey.iter().map(|(l, _)| *l).collect();
    let input = ramp_input(&levels);
    let n = (levels.len() + patches.len()) as u32;
    // Patch order: R, G, B, C, M, Y, each at 64, 128, 255.
    let (red255, green128, blue128) = (2, 4, 7);
    for version in [RenderVersion::V4, RenderVersion::V5] {
        let (_, _, out) = render_at(version, &[Op::ColorTemperature(-1.0)], n, 1, &input);
        let px = |i: usize| {
            let o = (levels.len() + i) * 4;
            [out[o] as f64, out[o + 1] as f64, out[o + 2] as f64]
        };
        for (i, c) in [(green128, 2), (blue128, 1), (red255, 0)] {
            let (got, want) = (px(i)[c], patches[i][c]);
            assert!(
                (got - want).abs() <= 4.0,
                "{version:?}: patch {i} channel {c}: {got} vs Picasa {want}"
            );
        }
        assert!(px(green128)[2] >= 10.0 && px(blue128)[1] >= 5.0);
    }
}

#[test]
fn fill_light_parity_is_monotonic_at_full_amount() {
    // A 256-step grey ramp through the fresh-edit path and the V5 float path.
    let ramp: Vec<u8> = (0..=255u8).flat_map(|v| [v, v, v, 255]).collect();
    for version in [RenderVersion::V4, RenderVersion::V5] {
        let (w, h, out) = render_at(version, &[Op::FillLight(1.0)], 256, 1, &ramp);
        assert_eq!((w, h), (256, 1));
        for x in 1..256 {
            assert!(
                out[x * 4] >= out[(x - 1) * 4],
                "{version:?}: step {x} fell from {} to {}",
                out[(x - 1) * 4],
                out[x * 4]
            );
        }
        assert!(out[255 * 4] >= 254, "{version:?}: white stays white");
    }
    // No version named: an empty stack plus the op.
    let stack = EditStack::from_ops([Op::FillLight(1.0)])
        .unwrap()
        .with_parity(true);
    let (_, _, out) = fotella_edit::apply(&stack, 256, 1, &ramp, 1);
    assert!((1..256).all(|x| out[x * 4] >= out[(x - 1) * 4]));
}

/// Picasa `warm=1` on test1.jpg: mean change per channel.
const PICASA_WARMIFY: [f64; 3] = [6.9, -7.6, -10.1];

#[test]
fn warmify_matches_picasa_and_renders_the_same_in_every_version() {
    let want = render_fixture(RenderVersion::V1, &[Op::Warmify(1.0)]);
    for version in [
        RenderVersion::V1,
        RenderVersion::V2,
        RenderVersion::V3,
        RenderVersion::V4,
        RenderVersion::V5,
    ] {
        assert_eq!(
            render_fixture(version, &[Op::Warmify(1.0)]),
            want,
            "{version:?}"
        );
        let d = fixture_dmean(version, &[Op::Warmify(1.0)]);
        assert_dmean_within(d, PICASA_WARMIFY, 5.0);
    }
}

#[test]
fn warmify_zero_is_identity_and_amount_blends() {
    let src = load_fixture();
    for version in [
        RenderVersion::V1,
        RenderVersion::V3,
        RenderVersion::V4,
        RenderVersion::V5,
    ] {
        assert_eq!(
            render_fixture(version, &[Op::Warmify(0.0)]),
            src,
            "{version:?}"
        );
    }
    let half = fixture_dmean(RenderVersion::V4, &[Op::Warmify(0.5)]);
    let full = fixture_dmean(RenderVersion::V4, &[Op::Warmify(1.0)]);
    for c in 0..3 {
        assert!(
            half[c].abs() < full[c].abs(),
            "half is weaker: {half:?} {full:?}"
        );
    }
    assert!(Op::Warmify(0.0).is_identity());
    assert!(Op::Warmify(-0.1).validate().is_err());
    assert!(Op::Warmify(1.1).validate().is_err());
}

#[test]
fn warmify_sidecar_round_trips() {
    let stack = EditStack::from_ops([Op::Warmify(0.65), Op::Exposure(0.2)])
        .unwrap()
        .with_parity(true);
    let record = StackRecord::V1(stack);
    let mut ini = LosslessIni::parse("");
    write_record(&mut ini, "a.jpg", &record);
    let text = ini.to_string_lossless();
    assert!(text.contains("warmify=0.65"), "{text}");
    let back = read_record(&LosslessIni::parse(&text), "a.jpg").unwrap();
    assert_eq!(back, record);
    // The fresh-edit path: an empty stack plus the op starts on the parity version.
    let fresh = EditStack::from_ops([Op::Warmify(1.0)])
        .unwrap()
        .with_parity(true);
    let src = load_fixture();
    let (_, _, out) = fotella_edit::apply(&fresh, FIXTURE_W, FIXTURE_H, &src, 1);
    assert_dmean_within(dmean(&src, &out), PICASA_WARMIFY, 5.0);
}

// ---- Film Grain (render versions 4 and 5) ----

fn grain(amount: f32, seed: u64) -> Op {
    Op::FilmGrain(fotella_edit::FilmGrain::new(amount, seed).unwrap())
}

/// The synthetic flat-grey wedge Picasa was measured on: steps 0, 32, 64, 128,
/// 192 and 255, each a 192 by 192 patch, side by side.
const WEDGE_STEPS: [u8; 6] = [0, 32, 64, 128, 192, 255];
const WEDGE_PATCH: u32 = 192;

fn wedge() -> (u32, u32, Vec<u8>) {
    let (w, h) = (WEDGE_PATCH * WEDGE_STEPS.len() as u32, WEDGE_PATCH);
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    for _ in 0..h {
        for x in 0..w {
            let v = WEDGE_STEPS[(x / WEDGE_PATCH) as usize];
            px.extend([v, v, v, 255]);
        }
    }
    (w, h, px)
}

/// Per wedge step: (mean of out minus the step, std of out), channel `c`.
fn wedge_stats(out: &[u8], w: u32, c: usize) -> Vec<(f64, f64)> {
    WEDGE_STEPS
        .iter()
        .enumerate()
        .map(|(k, &step)| {
            let vals: Vec<f64> = out
                .chunks(4)
                .enumerate()
                .filter(|(i, _)| (*i as u32 % w) / WEDGE_PATCH == k as u32)
                .map(|(_, p)| p[c] as f64)
                .collect();
            let n = vals.len() as f64;
            let mean = vals.iter().sum::<f64>() / n;
            let var = vals.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / n;
            (mean - step as f64, var.sqrt())
        })
        .collect()
}

/// Picasa 3.9 `PicnikGrain=1,<a>,0` on the flat-grey wedge: per step (0, 32,
/// 64, 128, 192, 255) the mean shift and std, in 8-bit levels, inner 192x192
/// of each patch (R = G = B). Fotella amount = a / 50. Evidence: PicasaToolchain
/// dossier-2026-11-11/editeval/retest-2026-11-15/closeout-refs-2026-11-16/
/// grain-measure.out (wedge__grain5a, 10a, 25a, 50a) and RESULTS.md; the model
/// fit: logs-1p0-closeout-2026-11-16/E/FIT.md (candidate e5, max mean error
/// 0.144, max std error 0.123).
#[allow(clippy::type_complexity)]
const PICASA_WEDGE_GRAIN: [(f32, [f64; 6], [f64; 6]); 4] = [
    (
        0.1,
        [0.0, -1.363, -2.219, -3.941, -5.423, -6.463],
        [0.0, 0.71, 1.217, 2.176, 3.164, 4.057],
    ),
    (
        0.2,
        [0.0, -2.182, -3.854, -7.209, -10.298, -13.034],
        [0.0, 1.133, 2.077, 4.018, 5.945, 7.834],
    ),
    (
        0.5,
        [0.0, -4.55, -8.627, -16.764, -24.471, -32.045],
        [0.0, 2.422, 4.761, 9.479, 14.155, 18.811],
    ),
    (
        1.0,
        [0.0, -8.588, -16.499, -32.804, -48.687, -63.868],
        [0.0, 4.689, 9.359, 18.667, 28.029, 37.361],
    ),
];
/// The FIT.md residual (0.144 mean, 0.123 std) plus sampling noise and margin.
const WEDGE_MEAN_TOL: f64 = 0.5;
const WEDGE_STD_TOL: f64 = 0.5;

#[test]
fn film_grain_parity_wedge_matches_picasa_mean_shift_and_std() {
    let (w, h, src) = wedge();
    for (amount, want_mean, want_std) in PICASA_WEDGE_GRAIN {
        let v4 = render_at(RenderVersion::V4, &[grain(amount, 7)], w, h, &src).2;
        let v5 = render_at(RenderVersion::V5, &[grain(amount, 7)], w, h, &src).2;
        assert_eq!(v4, v5, "amount {amount}: v4 and v5 write the same bytes");
        for (version, out) in [(RenderVersion::V4, &v4), (RenderVersion::V5, &v5)] {
            for c in 0..3 {
                for (k, (dm, sd)) in wedge_stats(out, w, c).into_iter().enumerate() {
                    let step = WEDGE_STEPS[k];
                    assert!(
                        (dm - want_mean[k]).abs() <= WEDGE_MEAN_TOL
                            && (sd - want_std[k]).abs() <= WEDGE_STD_TOL,
                        "{version:?} amount {amount} step {step} channel {c}: \
                         mean shift {dm:.3} std {sd:.3}, Picasa {} {}",
                        want_mean[k],
                        want_std[k]
                    );
                }
            }
            for (o, s) in out.chunks(4).zip(src.chunks(4)) {
                assert!(
                    o[..3].iter().zip(&s[..3]).all(|(a, b)| a <= b),
                    "brightened"
                );
                if s[0] == 0 {
                    assert_eq!(&o[..3], &[0, 0, 0], "step 0 stays 0");
                }
                assert_eq!(o[3], s[3], "alpha");
            }
        }
    }
}

#[test]
fn film_grain_parity_is_monochrome_and_never_brightens() {
    // Grey in, grey out on the wedge.
    let (w, h, src) = wedge();
    for version in [RenderVersion::V4, RenderVersion::V5] {
        let out = render_at(version, &[grain(0.5, 3)], w, h, &src).2;
        assert!(out.chunks(4).all(|p| p[0] == p[1] && p[1] == p[2]));
    }
    // On the colour fixture every pixel is one factor (255 - j) / 255 on all
    // three channels, j in 0..=J (J = 64 at amount 0.5).
    let src = load_fixture();
    for version in [RenderVersion::V4, RenderVersion::V5] {
        let out = render_fixture(version, &[grain(0.5, 3)]);
        for (o, s) in out.chunks(4).zip(src.chunks(4)) {
            let ok =
                (0u32..=64).any(|j| (0..3).all(|c| o[c] as u32 == s[c] as u32 * (255 - j) / 255));
            assert!(ok, "{version:?}: {s:?} -> {o:?} is not one shared factor");
            assert_eq!(o[3], s[3]);
        }
    }
}

#[test]
fn film_grain_parity_zero_is_identity_deterministic_and_follows_the_seed() {
    let src = load_fixture();
    for version in [RenderVersion::V4, RenderVersion::V5] {
        assert_eq!(render_fixture(version, &[grain(0.0, 9)]), src);
        let a = render_fixture(version, &[grain(0.3, 9)]);
        assert_eq!(a, render_fixture(version, &[grain(0.3, 9)]));
        assert_ne!(a, render_fixture(version, &[grain(0.3, 10)]));
        assert_ne!(a, src);
    }
    // The V4 render is the byte parity kernel exactly.
    let mut want = src.clone();
    fotella_image::ops::film_grain_with(
        &mut want,
        FIXTURE_W,
        FIXTURE_H,
        0.3,
        9,
        picasa_parity::SOURCE_ID,
        true,
    );
    assert_eq!(render_fixture(RenderVersion::V4, &[grain(0.3, 9)]), want);
}

#[test]
fn film_grain_v1_v2_v3_output_is_unchanged() {
    let src = load_fixture();
    let op = [grain(0.4, 7)];
    let v1 = render_fixture(RenderVersion::V1, &op);
    let mut want = src.clone();
    fotella_image::ops::film_grain(
        &mut want,
        FIXTURE_W,
        FIXTURE_H,
        0.4,
        7,
        picasa_parity::SOURCE_ID,
    );
    assert_eq!(v1, want, "v1 is the unchanged byte kernel");
    let v2 = render_fixture(RenderVersion::V2, &op);
    let v3 = render_fixture(RenderVersion::V3, &op);
    assert_eq!(v2, v3, "v2 and v3 share the grain kernel byte for byte");
    // The v1 to v3 kernel is zero-mean: it does not darken like the parity one.
    for version in [RenderVersion::V1, RenderVersion::V2, RenderVersion::V3] {
        let d = fixture_dmean(version, &op);
        assert!(d.iter().all(|v| v.abs() < 3.0), "{version:?}: {d:?}");
    }
    let v4 = render_fixture(RenderVersion::V4, &op);
    let v5 = render_fixture(RenderVersion::V5, &op);
    assert_ne!(v1, v4);
    assert_ne!(v3, v5);
    assert!(dmean(&src, &v4).iter().all(|v| *v < -3.0));
}

// ---- Soft Focus (render versions 4 and 5) ----

/// The Picasa default Soft Focus record `radblur=1,0.5,0.5,0,0` in Fotella
/// terms for the parity kernel: amount 1, size 0, sharpness 0, centred.
fn picasa_default_soft_focus() -> Op {
    Op::SoftFocus(fotella_edit::SoftFocus::new(1.0, 0.0, 0.0, 0.5, 0.5).unwrap())
}

const SF_W: u32 = 1024;
const SF_H: u32 = 768;

/// The fixture Picasa was measured on: a 1024x768 0/200 checker of 2 px cells.
fn checker() -> Vec<u8> {
    let mut px = Vec::with_capacity((SF_W * SF_H * 4) as usize);
    for y in 0..SF_H {
        for x in 0..SF_W {
            let v = if (x / 2 + y / 2) % 2 == 1 { 200 } else { 0 };
            px.extend([v, v, v, 255]);
        }
    }
    px
}

/// Green-channel (mean, std) of the pixels whose centre lies at a distance in
/// `[r0, r1)` from the image centre.
fn ring_stats(out: &[u8], r0: f64, r1: f64) -> (f64, f64) {
    let vals: Vec<f64> = out
        .chunks(4)
        .enumerate()
        .filter(|(i, _)| {
            let (x, y) = ((*i as u32 % SF_W) as f64, (*i as u32 / SF_W) as f64);
            let r = (x + 0.5 - 512.0).hypot(y + 0.5 - 384.0);
            r >= r0 && r < r1
        })
        .map(|(_, p)| p[1] as f64)
        .collect();
    let n = vals.len() as f64;
    let mean = vals.iter().sum::<f64>() / n;
    let var = vals.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / n;
    (mean, var.sqrt())
}

/// Picasa 3.9 `radblur=1,0.5,0.5,0,0` on the checker: green std by 20 px ring
/// (from the centre at 512, 384). Evidence: PicasaToolchain
/// dossier-2026-11-11/editeval/retest-2026-11-15/closeout-refs-2026-11-16/
/// sf-measure.out and RESULTS.md section 4; fit in
/// logs-1p0-closeout-2026-11-16/F/FIT.md (model std residual at most 0.37).
const PICASA_SF_STD: [(f64, f64); 7] = [
    (0.0, 99.13),
    (80.0, 85.77),
    (180.0, 50.48),
    (280.0, 14.94),
    (300.0, 9.63),
    (340.0, 2.26),
    (380.0, 0.09),
];
/// Picasa's checker means (sf-summary.out): inside r < 40 and outside r > 400.
const PICASA_SF_MEAN_IN: f64 = 99.503;
const PICASA_SF_MEAN_OUT: f64 = 98.042;
/// FIT.md residual (std 0.37, mean 0.04) plus a margin.
const SF_STD_TOL: f64 = 0.75;
const SF_MEAN_TOL: f64 = 0.25;

#[test]
fn soft_focus_parity_checker_matches_picasa_means_and_radial_std_profile() {
    let src = checker();
    let op = [picasa_default_soft_focus()];
    let v4 = render_at(RenderVersion::V4, &op, SF_W, SF_H, &src).2;
    let v5 = render_at(RenderVersion::V5, &op, SF_W, SF_H, &src).2;
    assert_eq!(v4, v5, "v4 and v5 write the same bytes");
    let (mean_in, _) = ring_stats(&v4, 0.0, 40.0);
    let (mean_out, std_out) = ring_stats(&v4, 400.0, 1.0e9);
    assert!(
        (mean_in - PICASA_SF_MEAN_IN).abs() <= SF_MEAN_TOL,
        "inside r<40 mean {mean_in:.3}, Picasa {PICASA_SF_MEAN_IN}"
    );
    // The blur works on encoded values: the checker stays near 100 (Picasa
    // 98.04), not the 146 a linear-light blur gives.
    assert!(
        (mean_out - PICASA_SF_MEAN_OUT).abs() <= SF_MEAN_TOL,
        "outside r>400 mean {mean_out:.3}, Picasa {PICASA_SF_MEAN_OUT}"
    );
    assert!(std_out < 1.0, "outside r>400 std {std_out:.3}");
    for (r0, want) in PICASA_SF_STD {
        let (_, sd) = ring_stats(&v4, r0, r0 + 20.0);
        assert!(
            (sd - want).abs() <= SF_STD_TOL,
            "ring {r0}-{}: std {sd:.3}, Picasa {want}",
            r0 + 20.0
        );
    }
    // Grey in, grey out; alpha kept.
    assert!(v4
        .chunks(4)
        .all(|p| p[0] == p[1] && p[1] == p[2] && p[3] == 255));
}

#[test]
fn soft_focus_parity_flat_stays_flat_exactly() {
    for rgb in [[128u8, 128, 128], [0, 0, 0], [255, 255, 255], [201, 87, 13]] {
        let src: Vec<u8> = (0..SF_W * SF_H)
            .flat_map(|_| [rgb[0], rgb[1], rgb[2], 255])
            .collect();
        for version in [RenderVersion::V4, RenderVersion::V5] {
            let out = render_at(version, &[picasa_default_soft_focus()], SF_W, SF_H, &src).2;
            assert!(
                out == src,
                "{version:?} {rgb:?}: a flat photo must not change"
            );
        }
    }
}

#[test]
fn soft_focus_parity_blurs_the_corner_and_keeps_the_centre() {
    let src = checker();
    for version in [RenderVersion::V4, RenderVersion::V5] {
        let out = render_at(version, &[picasa_default_soft_focus()], SF_W, SF_H, &src).2;
        // The corners: the 2 px checker is gone (Picasa std 0.57 for r > 500).
        for (x0, y0) in [
            (0u32, 0u32),
            (SF_W - 32, 0),
            (0, SF_H - 32),
            (SF_W - 32, SF_H - 32),
        ] {
            let block: Vec<f64> = (y0 + 16..y0 + 32)
                .flat_map(|y| (x0..x0 + 32).map(move |x| (x, y)))
                .map(|(x, y)| out[((y * SF_W + x) * 4 + 1) as usize] as f64)
                .collect();
            let n = block.len() as f64;
            let mean = block.iter().sum::<f64>() / n;
            let sd = (block.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / n).sqrt();
            assert!(
                sd < 8.0,
                "{version:?} corner ({x0},{y0}) still sharp: std {sd:.2}"
            );
        }
        // The centre stays the checker, a 200 square at most one level down.
        let i = ((384 * SF_W + 512) * 4) as usize;
        let j = ((384 * SF_W + 514) * 4) as usize;
        assert!(out[i] == src[i] || out[i] + 1 == src[i]);
        assert!(out[j] == src[j] || out[j] + 1 == src[j]);
    }
}

#[test]
fn soft_focus_parity_v4_is_the_byte_kernel_and_repeats_exactly() {
    let src = load_fixture();
    let op = Op::SoftFocus(fotella_edit::SoftFocus::new(0.8, 0.2, 0.4, 0.45, 0.55).unwrap());
    let mut want = src.clone();
    fotella_image::ops::soft_focus_with(
        &mut want,
        FIXTURE_W,
        FIXTURE_H,
        0.8,
        0.2,
        0.4,
        [0.45, 0.55],
        true,
    );
    let v4 = render_fixture(RenderVersion::V4, std::slice::from_ref(&op));
    assert_eq!(v4, want);
    assert_eq!(
        v4,
        render_fixture(RenderVersion::V4, std::slice::from_ref(&op))
    );
    let v5 = render_fixture(RenderVersion::V5, std::slice::from_ref(&op));
    assert_eq!(v5, v4);
    assert_eq!(
        v5,
        render_fixture(RenderVersion::V5, std::slice::from_ref(&op))
    );
    let zero = Op::SoftFocus(fotella_edit::SoftFocus::new(0.0, 0.2, 0.4, 0.45, 0.55).unwrap());
    for version in [RenderVersion::V4, RenderVersion::V5] {
        assert_eq!(render_fixture(version, std::slice::from_ref(&zero)), src);
    }
}

#[test]
fn soft_focus_v1_v2_v3_output_is_unchanged() {
    let src = load_fixture();
    let (amount, size, sharp, centre) = (0.8f32, 0.2f32, 0.4f32, [0.45f32, 0.55f32]);
    let op = [Op::SoftFocus(
        fotella_edit::SoftFocus::new(amount, size, sharp, centre[0], centre[1]).unwrap(),
    )];
    let v1 = render_fixture(RenderVersion::V1, &op);
    let mut want = src.clone();
    fotella_image::ops::soft_focus(&mut want, FIXTURE_W, FIXTURE_H, amount, size, sharp, centre);
    assert_eq!(v1, want, "v1 is the unchanged linear-light byte kernel");
    let v2 = render_fixture(RenderVersion::V2, &op);
    let v3 = render_fixture(RenderVersion::V3, &op);
    let mut im =
        fotella_image::linear::LinearImage::from_srgb8(FIXTURE_W, FIXTURE_H, &src).unwrap();
    fotella_image::float::effects::soft_focus(&mut im, amount, size, sharp, centre).unwrap();
    let float_want = im.to_srgb8();
    assert_eq!(
        v2, float_want,
        "v2 is the unchanged linear-light float kernel"
    );
    assert_eq!(
        v3, float_want,
        "v3 is the unchanged linear-light float kernel"
    );
    assert_ne!(v1, render_fixture(RenderVersion::V4, &op));
    assert_ne!(v3, render_fixture(RenderVersion::V5, &op));
    // On the checker the v1 kernel still blurs in linear light (outside mean
    // near 146), the parity one does not.
    let src = checker();
    let pd = [picasa_default_soft_focus()];
    let v1 = render_at(RenderVersion::V1, &pd, SF_W, SF_H, &src).2;
    let (mean_out, _) = ring_stats(&v1, 400.0, 1.0e9);
    assert!(mean_out > 140.0, "v1 outside mean {mean_out:.3}");
}

// ---- Red-eye (render versions 4 and 5) ----

/// Skin with a pale red pupil disc (linear r / max(g, b) about 3.4) inside a
/// rim of about 2.4, and one red-eye region over it.
fn red_eye_scene() -> (u32, u32, Vec<u8>, Op) {
    let (w, h) = (96u32, 64u32);
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    for i in 0..w * h {
        let (x, y) = ((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
        let d = (x - 40.0).hypot(y - 30.0);
        let c = if d <= 6.0 {
            [125, 62, 70]
        } else if d <= 9.0 {
            [150, 95, 100]
        } else {
            [220, 170, 140]
        };
        px.extend(c);
        px.push(255);
    }
    let op = Op::RedEye(fotella_edit::RedEye::new(1.0, &[[0.25, 0.2, 0.33, 0.5]]).unwrap());
    (w, h, px, op)
}

#[test]
fn red_eye_v4_and_v5_write_the_same_bytes_and_grey_the_pale_pupil() {
    let (w, h, src, op) = red_eye_scene();
    let v4 = render_at(RenderVersion::V4, std::slice::from_ref(&op), w, h, &src).2;
    let v5 = render_at(RenderVersion::V5, std::slice::from_ref(&op), w, h, &src).2;
    assert_eq!(v4, v5, "v4 and v5 write the same bytes");
    let at = |b: &[u8], x: u32, y: u32| {
        let i = ((y * w + x) * 4) as usize;
        [b[i], b[i + 1], b[i + 2]]
    };
    // Picasa leaves the pupil neutral grey near (G + B) / 2: [125, 62, 70] in.
    let p = at(&v4, 40, 30);
    assert!(p.iter().all(|c| (60..=72).contains(c)), "{p:?}");
    assert!(p[0].abs_diff(p[2]) <= 1, "{p:?}");
    // Skin is unchanged, inside and outside the region.
    assert_eq!(at(&v4, 30, 30), at(&src, 30, 30));
    assert_eq!(at(&v4, 2, 2), at(&src, 2, 2));
}

#[test]
fn red_eye_v1_v2_v3_output_is_unchanged() {
    let (w, h, src, op) = red_eye_scene();
    let Op::RedEye(r) = &op else { unreachable!() };
    let ops = std::slice::from_ref(&op);
    let v1 = render_at(RenderVersion::V1, ops, w, h, &src).2;
    let mut want = src.clone();
    fotella_image::ops::red_eye(
        &mut want,
        w,
        fotella_image::ops::Band::whole(h),
        r.strength(),
        r.regions(),
    );
    assert_eq!(v1, want, "v1 is the unchanged byte kernel");
    // The v1 gate starts at ratio 4, so the pale pupil keeps its red.
    assert_eq!(v1, src);
    let v2 = render_at(RenderVersion::V2, ops, w, h, &src).2;
    let v3 = render_at(RenderVersion::V3, ops, w, h, &src).2;
    assert_eq!(v2, v3, "v2 and v3 share the red-eye kernel byte for byte");
    let v4 = render_at(RenderVersion::V4, ops, w, h, &src).2;
    let v5 = render_at(RenderVersion::V5, ops, w, h, &src).2;
    assert_ne!(v1, v4);
    assert_ne!(v3, v5);
}
