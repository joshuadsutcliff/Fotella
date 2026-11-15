//! Retouch render version 2: the copied patch takes the brightness and colour
//! of the target's surroundings. Version 1 records keep rendering as written.

#[path = "support/picasa_parity.rs"]
mod picasa_parity;

use fotella_catalog::LosslessIni;
use fotella_edit::{
    apply, read_record, read_stack, write_record, EditStack, Op, OpKind, Patch, RenderVersion,
    RetouchStack, StackRecord, RETOUCH_RENDER_VERSION,
};
use picasa_parity::{assert_dmean_within, load_fixture, render_fixture, FIXTURE_H, FIXTURE_W};

/// Picasa Retouch on test1.jpg: target (926, 414), source (828, 605) of 1024x768.
const TARGET: [f32; 2] = [0.9043, 0.5391];
const SOURCE: [f32; 2] = [0.8086, 0.7878];
/// Region (896,384)-(956,444) on the 1024x768 photo, scaled by 1/4 for the fixture.
const REGION: (usize, usize, usize, usize) = (224, 96, 239, 111);
/// Picasa's dmean inside the region, from the dossier's `08-retouch.jpg`.
const PICASA_REGION_DMEAN: [f64; 3] = [11.2, 6.5, 1.4];

fn patch() -> Patch {
    Patch::new(TARGET, SOURCE, 0.05, 0.5, 1.0).unwrap()
}

fn retouch(version: u32) -> Op {
    Op::Retouch(
        RetouchStack::from_patches(vec![patch()])
            .unwrap()
            .with_render_version(version)
            .unwrap(),
    )
}

/// Per-channel mean of `out` minus `src` over the region.
fn region_dmean(src: &[u8], out: &[u8]) -> [f64; 3] {
    let (x0, y0, x1, y1) = REGION;
    let (mut d, mut n) = ([0.0f64; 3], 0.0);
    for y in y0..=y1 {
        for x in x0..=x1 {
            let i = (y * FIXTURE_W as usize + x) * 4;
            for c in 0..3 {
                d[c] += out[i + c] as f64 - src[i + c] as f64;
            }
            n += 1.0;
        }
    }
    d.map(|v| v / n)
}

#[test]
fn the_current_retouch_version_is_2_and_new_lists_write_it() {
    assert_eq!(RETOUCH_RENDER_VERSION, 2);
    let list = RetouchStack::new().with_patch(patch()).unwrap();
    assert_eq!(list.render_version(), 2);
    let stack = EditStack::from_ops([Op::Retouch(list)]).unwrap();
    let mut ini = LosslessIni::parse("");
    write_record(&mut ini, "a.jpg", &StackRecord::V1(stack));
    assert!(ini.to_string_lossless().contains("retouch=retouch(2;"));
}

#[test]
fn the_parser_accepts_versions_1_and_2_and_refuses_3_and_0() {
    let body = "0.9043,0.5391,0.8086,0.7878,0.05,0.5,1";
    for (version, ok) in [(0, false), (1, true), (2, true), (3, false), (99, false)] {
        let text = format!("[fotella.edit:a.jpg]\nretouch=retouch({version};{body})\n");
        let got = read_stack(&LosslessIni::parse(&text), "a.jpg");
        match (ok, got) {
            (true, Ok(stack)) => {
                let Some(Op::Retouch(list)) = stack.get(OpKind::Retouch) else {
                    panic!("version {version} lost its retouch")
                };
                assert_eq!(list.render_version(), version);
                assert_eq!(list.len(), 1);
            }
            (false, got) => assert!(
                got.is_err() || got.unwrap().get(OpKind::Retouch).is_none(),
                "version {version} must be refused"
            ),
            (true, Err(e)) => panic!("version {version} must parse: {e}"),
        }
    }
}

#[test]
fn a_version_1_record_round_trips_as_version_1() {
    let text = "[fotella.edit:a.jpg]\nretouch=retouch(1;0.9043,0.5391,0.8086,0.7878,0.05,0.5,1)\n";
    let stack = read_stack(&LosslessIni::parse(text), "a.jpg").unwrap();
    let mut ini = LosslessIni::parse("");
    write_record(&mut ini, "a.jpg", &StackRecord::V1(stack));
    let out = ini.to_string_lossless();
    assert!(out.contains("retouch=retouch(1;"), "{out}");
    // Adding a patch to a version 1 list keeps it version 1: the old patches
    // must not change under the photo.
    let Some(Op::Retouch(list)) = read_stack(&LosslessIni::parse(&out), "a.jpg")
        .unwrap()
        .get(OpKind::Retouch)
    else {
        panic!("retouch")
    };
    assert_eq!(list.with_patch(patch()).unwrap().render_version(), 1);
}

#[test]
fn version_2_lightens_the_region_like_picasa_and_does_not_darken_the_target() {
    let src = load_fixture();
    let v1 = render_fixture(RenderVersion::V4, &[retouch(1)]);
    let v2 = render_fixture(RenderVersion::V4, &[retouch(2)]);
    let d1 = region_dmean(&src, &v1);
    let d2 = region_dmean(&src, &v2);
    assert!(
        d1.iter().all(|v| *v < 0.0),
        "the unadapted clone darkens the target: {d1:?}"
    );
    assert!(
        d2.iter().all(|v| *v > 0.0),
        "the adapted patch must not darken the target: {d2:?}"
    );
    assert_dmean_within(d2, PICASA_REGION_DMEAN, 5.0);
    // Nothing outside the target disc and its ring moved.
    let (w, h) = (FIXTURE_W as usize, FIXTURE_H as usize);
    for y in 0..h {
        for x in 0..w {
            if x.abs_diff(231) > 10 || y.abs_diff(103) > 10 {
                let i = (y * w + x) * 4;
                assert_eq!(v2[i..i + 4], src[i..i + 4], "pixel ({x},{y}) moved");
            }
        }
    }
}

#[test]
fn versions_1_and_2_differ_and_v1_is_the_unadapted_render_in_v1_v2_and_v4() {
    let src = load_fixture();
    let v1_v1 = render_fixture(RenderVersion::V1, &[retouch(1)]);
    let v4_v1 = render_fixture(RenderVersion::V4, &[retouch(1)]);
    // A version 1 retouch record in a V4 stack renders the old way, byte for byte.
    assert_eq!(v1_v1, v4_v1);
    assert_ne!(v1_v1, src);
    let v1_v2 = render_fixture(RenderVersion::V1, &[retouch(2)]);
    assert_ne!(v1_v1, v1_v2);
    // The float path (stack version 2) adapts the same way within rounding.
    let f2 = render_fixture(RenderVersion::V2, &[retouch(2)]);
    let d = region_dmean(&src, &f2);
    assert_dmean_within(d, PICASA_REGION_DMEAN, 5.0);
    let f1 = render_fixture(RenderVersion::V2, &[retouch(1)]);
    assert!(region_dmean(&src, &f1).iter().all(|v| *v < 0.0));
}

#[test]
fn a_fresh_edit_with_no_version_named_writes_retouch_2_and_adapts() {
    // An empty stack plus the op, no version named: what the app does.
    let src = load_fixture();
    let list = RetouchStack::new().with_patch(patch()).unwrap();
    let stack = EditStack::new().with_parity(true);
    let mut stack = stack;
    stack.set(Op::Retouch(list)).unwrap();
    let record = StackRecord::V1(stack.clone());
    let mut ini = LosslessIni::parse("");
    write_record(&mut ini, "a.jpg", &record);
    let back = read_record(&LosslessIni::parse(&ini.to_string_lossless()), "a.jpg").unwrap();
    assert!(ini.to_string_lossless().contains("retouch(2;"));
    let StackRecord::V1(back) = back else {
        panic!("byte record")
    };
    let (_, _, out) = apply(&back, FIXTURE_W, FIXTURE_H, &src, 1);
    assert_dmean_within(region_dmean(&src, &out), PICASA_REGION_DMEAN, 5.0);
}
