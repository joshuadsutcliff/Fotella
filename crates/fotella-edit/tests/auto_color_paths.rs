//! Every Auto Color path stores gains from the one constructor
//! ([`fotella_edit::auto_color_balance`]), whatever else the record holds, and
//! a stored balance renders from its gains alone. Self-contained: the fixture is
//! embedded, no environment, no user path.

#![allow(clippy::chunks_exact_to_as_chunks, clippy::needless_range_loop)]

#[path = "support/picasa_parity.rs"]
mod picasa_parity;

use fotella_catalog::LosslessIni;
use fotella_edit::{
    analysis_sample, analysis_scale, auto_color_balance, auto_color_sampled, auto_color_v6,
    migrate_final_crop, promote_v1_to_final_crop, read_record, render, write_record, CropRect,
    EditStack, FloatStack, NeutralBalance, Op, Patch, RenderVersion, Rendered, RetouchStack,
    StackRecord,
};
use picasa_parity::{load_fixture, render_at, FIXTURE_H, FIXTURE_W, SOURCE_ID};

/// The test fixture with a warm cast, so Auto Color has something to correct.
fn cast_photo() -> Vec<u8> {
    let mut px = load_fixture();
    for p in px.chunks_exact_mut(4) {
        p[0] = (f32::from(p[0]) * 1.12).min(255.0) as u8;
        p[2] = (f32::from(p[2]) * 0.88) as u8;
    }
    px
}

fn crop() -> Op {
    Op::Crop(CropRect {
        x: 0.1,
        y: 0.1,
        w: 0.7,
        h: 0.8,
    })
}

fn exposure() -> Op {
    Op::Exposure(0.25)
}

fn retouch() -> Op {
    Op::Retouch(
        RetouchStack::from_patches(vec![
            Patch::new([0.3, 0.3], [0.7, 0.6], 0.15, 0.5, 1.0).unwrap()
        ])
        .unwrap(),
    )
}

/// What the lightbox button, I'm Feeling Lucky and batch Auto Color do for the
/// fixture on a record rendering with `parity` kernels.
fn stored_gains(parity: bool) -> Option<NeutralBalance> {
    let src = cast_photo();
    let scale = analysis_scale(FIXTURE_W, FIXTURE_H, src.len());
    let (_, _, px) = analysis_sample(FIXTURE_W, FIXTURE_H, &src);
    auto_color_balance(&px, parity, scale)
}

/// A warm cast over most of the frame, with the refinement active.
fn warm_surface() -> Vec<u8> {
    let mut v = Vec::new();
    for i in 0..6000u32 {
        let n = (i.wrapping_mul(2654435761) >> 29) as i32 % 3 - 1;
        let c = [135 + n, 128, 122 - n].map(|c| c.clamp(0, 255) as u8);
        v.extend_from_slice(&[c[0], c[1], c[2], 255]);
    }
    v
}

#[test]
fn every_path_gets_the_v6_gains_on_a_parity_record() {
    let px = warm_surface();
    let tidy = |g: NeutralBalance| NeutralBalance {
        l: (g.l * 1e4).round() / 1e4,
        m: (g.m * 1e4).round() / 1e4,
        s: (g.s * 1e4).round() / 1e4,
    };
    let v6 = auto_color_v6(&px, 1.0).map(tidy);
    assert!(v6.is_some());
    assert_eq!(auto_color_balance(&px, true, 1.0), v6);
    assert_ne!(
        auto_color_balance(&px, true, 1.0),
        auto_color_sampled(&px, true, 1.0).map(tidy),
        "the fixture must tell the v6 white from Picasa's"
    );
}

#[test]
fn a_non_parity_record_gets_the_same_white_in_its_own_kernel() {
    let px = warm_surface();
    let g = auto_color_balance(&px, false, 1.0).expect("a cast is corrected");
    let v5 = auto_color_sampled(&px, false, 1.0).unwrap();
    assert_ne!((g.l, g.m, g.s), (v5.l, v5.m, v5.s), "refined, not v3's");
    // Bradford gains neutralise the white the cone gains neutralise: the two
    // agree to a few percent, not to the digit.
    let cone = auto_color_balance(&px, true, 1.0).unwrap();
    for (a, b) in [(g.l, cone.l), (g.m, cone.m), (g.s, cone.s)] {
        assert!((a - b).abs() < 0.08, "{a} vs {b}");
    }
    // Four decimals, as a stored balance keeps.
    assert_eq!(g.l, (g.l * 1e4).round() / 1e4);
}

/// The record of `version` holding `ops`, ready to take a stored balance.
fn record(version: RenderVersion, ops: &[Op]) -> StackRecord {
    let (w, h) = (FIXTURE_W, FIXTURE_H);
    match version {
        RenderVersion::V3 => {
            let v2 = StackRecord::V2(FloatStack::from_ops(ops.iter().cloned()).unwrap());
            migrate_final_crop(&v2, w, h).unwrap()
        }
        RenderVersion::V4 => StackRecord::V1(
            EditStack::from_ops(ops.iter().cloned())
                .unwrap()
                .with_parity(true),
        ),
        RenderVersion::V5 => promote_v1_to_final_crop(
            &EditStack::from_ops(ops.iter().cloned())
                .unwrap()
                .with_parity(true),
            w,
            h,
        )
        .unwrap(),
        _ => unreachable!(),
    }
}

fn pixels(r: &StackRecord) -> Vec<u8> {
    let src = cast_photo();
    match render(r, FIXTURE_W, FIXTURE_H, &src, SOURCE_ID).expect("renders") {
        Rendered::Float(img) => img.to_srgb8(),
        Rendered::Byte { rgba, .. } => rgba,
    }
}

/// Add `op` to `r` the way an edit does, through the record's own setter.
fn with_op(r: StackRecord, op: Op) -> StackRecord {
    match r {
        StackRecord::V1(mut s) => {
            s.set(op).unwrap();
            StackRecord::V1(s)
        }
        StackRecord::V2(mut s) => {
            s.set(op).unwrap();
            StackRecord::V2(s)
        }
        StackRecord::V3(mut s) => {
            s.set(op).unwrap();
            StackRecord::V3(s)
        }
    }
}

#[test]
fn first_edit_and_existing_edit_paths_store_the_same_gains_and_pixels() {
    for (version, parity) in [
        (RenderVersion::V3, false),
        (RenderVersion::V4, true),
        (RenderVersion::V5, true),
    ] {
        let gains = stored_gains(parity).expect("the fixture has a cast");
        let balance = Op::NeutralBalance(gains);
        // First edit: the empty record takes only the balance.
        let first = pixels(&with_op(record(version, &[]), balance.clone()));
        // Pixels are the same as rendering the balance as a fresh op of that
        // version, whatever helper builds the record.
        let direct = render_at(
            version,
            std::slice::from_ref(&balance),
            FIXTURE_W,
            FIXTURE_H,
            &cast_photo(),
        )
        .2;
        assert_eq!(first, direct, "{version:?} first edit");
        for prior in [crop(), exposure()] {
            // Auto Color added after the prior op, and before it: same record,
            // same pixels. The stored op does not depend on what came first.
            let after = with_op(
                record(version, std::slice::from_ref(&prior)),
                balance.clone(),
            );
            let before = with_op(
                record(version, std::slice::from_ref(&balance)),
                prior.clone(),
            );
            assert_eq!(pixels(&after), pixels(&before), "{version:?} {prior:?}");
            assert_eq!(after.render_version(), version, "no promotion");
            // The prior op keeps its own v-version kernel: the record without the
            // balance renders as it did.
            let plain = pixels(&record(version, std::slice::from_ref(&prior)));
            assert_ne!(plain, pixels(&after), "the balance is applied");
        }
    }
}

#[test]
fn auto_color_then_retouch_and_retouch_then_auto_color_persist_and_render() {
    let gains = stored_gains(true).expect("the fixture has a cast");
    let balance = Op::NeutralBalance(gains);
    let src = cast_photo();
    let plain = pixels(&StackRecord::V1(
        EditStack::from_ops([]).unwrap().with_parity(true),
    ));
    let mut renders = Vec::new();
    for order in [[balance.clone(), retouch()], [retouch(), balance.clone()]] {
        let mut s = EditStack::from_ops([]).unwrap().with_parity(true);
        for op in order {
            s.set(op).expect("a version 4 record holds both");
        }
        let rec = StackRecord::V1(s);
        assert_eq!(rec.render_version(), RenderVersion::V4);
        let mut ini = LosslessIni::default();
        write_record(&mut ini, "a.jpg", &rec);
        let text = ini.to_string_lossless();
        assert!(
            text.contains("neutralbalance=") && text.contains("retouch="),
            "{text}"
        );
        let back = read_record(&ini, "a.jpg").unwrap();
        assert_eq!(back, rec);
        let out = pixels(&back);
        assert_eq!(out, pixels(&rec));
        assert_ne!(out, plain);
        renders.push(out);
    }
    assert_eq!(renders[0], renders[1], "op order is not a render input");
    // The retouch itself reached the render: dropping it changes pixels.
    let no_retouch = pixels(&StackRecord::V1(
        EditStack::from_ops([balance]).unwrap().with_parity(true),
    ));
    assert_ne!(no_retouch, renders[0]);
    let _ = src;
}

// Sidecars written before this change, byte for byte as the writer made them.
const V4_SIDECAR: &str = "[fotella.edit:a.jpg]\nschema_version=4\nrender_version=4\nexposure=0.2\nneutralbalance=balance(1.0312,0.9921,0.9644);color_model=linear-rec709\n";

fn legacy_ops() -> [Op; 2] {
    [
        Op::Exposure(0.2),
        Op::NeutralBalance(NeutralBalance {
            l: 1.0312,
            m: 0.9921,
            s: 0.9644,
        }),
    ]
}

#[test]
fn old_sidecars_load_and_render_as_they_did() {
    let src = cast_photo();
    for (version, text) in [
        (RenderVersion::V4, V4_SIDECAR.to_string()),
        (
            RenderVersion::V5,
            V4_SIDECAR.replace("version=4", "version=5"),
        ),
        // A 6/6 sidecar from a development build is still read, as version 5.
        (
            RenderVersion::V6,
            V4_SIDECAR.replace("version=4", "version=6"),
        ),
    ] {
        let ini = LosslessIni::parse_bytes(Some(text.as_bytes())).unwrap();
        let rec = read_record(&ini, "a.jpg").unwrap();
        assert_eq!(rec.render_version(), version);
        let want_version = if version == RenderVersion::V6 {
            RenderVersion::V5
        } else {
            version
        };
        let want = render_at(want_version, &legacy_ops(), FIXTURE_W, FIXTURE_H, &src).2;
        assert_eq!(pixels(&rec), want, "{version:?}");
    }
}
