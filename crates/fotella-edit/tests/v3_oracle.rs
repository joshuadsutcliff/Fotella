//! Requirements Q4 and Q13: the V3 tier 2 oracle, its independent geometry
//! assertion, its control against the wrong-order render, and the non-flat guard.
//!
//! `render_linear_diagnostic` shares `final_crop_ops` and `render_float_ops` with
//! `render`, so agreement between the two says nothing about op order. The
//! geometry assertion and the V2-order control are what test the order.

#[path = "support/non_flat.rs"]
mod non_flat;

use fotella_core::MemoryGovernor;
use fotella_edit::{
    execute_plan, plan_float_work, render, render_linear_diagnostic, CropRect, EditError,
    EditStack, FinalCropStack, FloatStack, FloatWork, Op, Output, Rendered, Rotate, StackRecord,
};
use fotella_image::linear::LinearImage;
use non_flat::{assert_non_flat, assert_shift_fails, axis_energy};

const SOURCE_ID: u64 = 11;
const WIDTH: u32 = 120;
const HEIGHT: u32 = 90;

/// Section 1, tier 2, lossless pre-display sRGB8.
const LOSSLESS_LINF: u8 = 1;
const LOSSLESS_MAE: f64 = 0.02;
/// Section 1, tier 2, the paired positive control.
const CONTROL_MAE_GLOBAL: f64 = 8.0;
const CONTROL_MAE_LOCAL: f64 = 12.0;

/// A triangle wave at its own period on each channel: steep gradients and regular
/// edges with no flat run and no clipping, so a content shift of a few pixels
/// scores far above the local control bound.
fn fixture() -> Vec<u8> {
    let wave = |at: u32, slope: u32| -> u8 {
        let phase = (at * slope) % 400;
        (if phase < 200 { phase } else { 400 - phase } + 20) as u8
    };
    let mut rgba = Vec::with_capacity((WIDTH * HEIGHT * 4) as usize);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            rgba.extend_from_slice(&[wave(x, 9), wave(y, 11), wave(x + y, 5), 255]);
        }
    }
    rgba
}

fn ops() -> Vec<Op> {
    vec![
        Op::Crop(CropRect {
            x: 0.22,
            y: 0.28,
            w: 0.4,
            h: 0.35,
        }),
        Op::Straighten(10.0),
        Op::Exposure(0.25),
    ]
}

fn float_of(rendered: Rendered) -> LinearImage {
    match rendered {
        Rendered::Float(image) => image,
        _ => panic!("a float record renders float"),
    }
}

fn reference(record: &StackRecord) -> LinearImage {
    let source = LinearImage::from_srgb8(WIDTH, HEIGHT, &fixture()).unwrap();
    render_linear_diagnostic(record, source, SOURCE_ID).unwrap()
}

fn via_render(record: &StackRecord) -> LinearImage {
    float_of(render(record, WIDTH, HEIGHT, &fixture(), SOURCE_ID).unwrap())
}

/// The planned production path, tiled or contiguous as the planner chooses.
fn via_plan(record: &StackRecord) -> LinearImage {
    let rgba = fixture();
    let mut source = fotella_image::tiled::Srgb8TileSource::new(WIDTH, HEIGHT, &rgba).unwrap();
    let governor = MemoryGovernor::new(1 << 28).unwrap();
    let work = FloatWork {
        record,
        source: &source,
        retained_bytes: 0,
        interactive: true,
        export: None,
        available_temporary_bytes: u64::MAX,
    };
    let plan = plan_float_work(&work, &governor).unwrap();
    let execution = execute_plan(record, &plan, &mut source, SOURCE_ID, &governor, None).unwrap();
    match execution.output {
        Output::Image(image) => image.image().clone(),
        Output::Tiled(tiled) => tiled.to_linear_diagnostic().unwrap(),
        other => panic!("a preview plan returned {other:?}"),
    }
}

fn passes_linear(actual: &LinearImage, expected: &LinearImage) -> bool {
    actual.width() == expected.width()
        && actual.height() == expected.height()
        && actual
            .pixels()
            .iter()
            .flatten()
            .zip(expected.pixels().iter().flatten())
            .all(|(a, e)| (a - e).abs() <= 1e-6 + 1e-5 * a.abs().max(e.abs()))
}

/// `(L-infinity, MAE)` over R, G and B.
fn rgb_distance(actual: &[u8], expected: &[u8]) -> (u8, f64) {
    assert_eq!(actual.len(), expected.len());
    let (mut linf, mut sum) = (0u8, 0u64);
    for (a, e) in actual
        .as_chunks::<4>()
        .0
        .iter()
        .zip(expected.as_chunks::<4>().0)
    {
        for c in 0..3 {
            let d = a[c].abs_diff(e[c]);
            linf = linf.max(d);
            sum += u64::from(d);
        }
    }
    (linf, sum as f64 / (actual.len() / 4 * 3) as f64)
}

fn passes_lossless(actual: &[u8], expected: &[u8]) -> bool {
    let (linf, mae) = rgb_distance(actual, expected);
    linf <= LOSSLESS_LINF && mae <= LOSSLESS_MAE
}

fn assert_opaque_corners(image: &LinearImage) {
    let (w, h) = (image.width() as usize, image.height() as usize);
    for at in [0, w - 1, (h - 1) * w, h * w - 1] {
        assert!(image.pixels()[at][3] > 0.99, "corner {at} is opaque");
    }
}

/// The frame a V3 render must produce, worked out here and not by the crate: the
/// bounding box of the rotated frame, then the crop's size as a fraction of it.
fn independent_frame(width: f64, height: f64, deg: f64, crop_w: f64, crop_h: f64) -> (u32, u32) {
    let (sin, cos) = deg.to_radians().sin_cos();
    let frame_w = (width * cos + height * sin).ceil();
    let frame_h = (width * sin + height * cos).ceil();
    (
        (crop_w * frame_w).round() as u32,
        (crop_h * frame_h).round() as u32,
    )
}

#[test]
fn v3_oracle_agrees_with_render_and_with_the_planned_path() {
    let record = StackRecord::V3(FinalCropStack::from_ops(ops()).unwrap());
    let expected = reference(&record);
    let expected8 = expected.to_srgb8();

    assert_non_flat(
        &expected8,
        expected.width(),
        expected.height(),
        LOSSLESS_MAE,
    );
    assert_shift_fails(
        &expected8,
        expected.width(),
        expected.height(),
        passes_lossless,
    );

    for (path, actual) in [("render", via_render(&record)), ("plan", via_plan(&record))] {
        assert!(
            passes_linear(&actual, &expected),
            "{path} differs from the reference per value"
        );
        assert!(
            passes_lossless(&actual.to_srgb8(), &expected8),
            "{path} differs from the reference in sRGB8"
        );
    }
}

#[test]
fn v3_geometry_is_the_final_frame_with_opaque_corners() {
    let record = StackRecord::V3(FinalCropStack::from_ops(ops()).unwrap());
    let image = reference(&record);
    assert_eq!(
        (image.width(), image.height()),
        independent_frame(120.0, 90.0, 10.0, 0.4, 0.35)
    );
    assert_opaque_corners(&image);
}

/// A quarter turn first swaps the frame the straighten and the crop see. The
/// acceptance rotation case is a stored Rotate on a V3 fixture (section 6).
#[test]
fn v3_geometry_holds_a_stored_rotate() {
    let mut with_rotate = ops();
    with_rotate.push(Op::Rotate(Rotate::Cw90));
    let record = StackRecord::V3(FinalCropStack::from_ops(with_rotate).unwrap());
    let image = reference(&record);
    assert_eq!(
        (image.width(), image.height()),
        independent_frame(90.0, 120.0, 10.0, 0.4, 0.35)
    );
    assert_opaque_corners(&image);
    assert!(passes_linear(&via_render(&record), &image));
}

/// The positive control: the same ops rendered in V2 order, crop before
/// straighten, must differ at the section 1 bound. Without this a reference that
/// fell back to V2 order would pass every comparison above.
///
/// The two frames need not match in size, so the control compares their common
/// top-left region, with no resample. Both renders are in hand at 1:1.
#[test]
fn v3_order_differs_from_the_v2_order_render() {
    let v3 = reference(&StackRecord::V3(FinalCropStack::from_ops(ops()).unwrap()));
    let v2 = reference(&StackRecord::V2(FloatStack::from_ops(ops()).unwrap()));
    let (w, h) = (v3.width().min(v2.width()), v3.height().min(v2.height()));
    let window = |image: &LinearImage| -> Vec<u8> {
        let rgba = image.to_srgb8();
        let stride = image.width() as usize * 4;
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h as usize {
            out.extend_from_slice(&rgba[y * stride..y * stride + w as usize * 4]);
        }
        out
    };
    let (v3_window, v2_window) = (window(&v3), window(&v2));
    let (_, global) = rgb_distance(&v3_window, &v2_window);

    // A local region: the central quarter of the common window.
    let inner = |rgba: &[u8]| -> Vec<u8> {
        let stride = w as usize * 4;
        let mut out = Vec::new();
        for y in (h as usize / 4)..(h as usize * 3 / 4) {
            let x0 = w as usize / 4 * 4;
            let x1 = w as usize * 3 / 4 * 4;
            out.extend_from_slice(&rgba[y * stride + x0..y * stride + x1]);
        }
        out
    };
    let (_, local) = rgb_distance(&inner(&v3_window), &inner(&v2_window));
    eprintln!(
        "Q4 control: global {global}, local {local}, frames {}x{} and {}x{}, energy {:?}",
        v3.width(),
        v3.height(),
        v2.width(),
        v2.height(),
        axis_energy(&v3.to_srgb8(), v3.width(), v3.height())
    );
    // The local bound alone: V2's transparent wedges lift the global figure with
    // no help from the content, so it could pass while the frame barely moved.
    assert!(
        local >= CONTROL_MAE_LOCAL,
        "V3 and V2 order are too close to prove the order: global {global}, local {local}"
    );
    assert!(global >= CONTROL_MAE_GLOBAL, "global {global}");
    assert!(!passes_lossless(&v3_window, &v2_window));
}

/// V2 keeps its old path, byte for byte: crop, then straighten, as stored.
#[test]
fn the_v2_reference_stays_in_v2_order() {
    let record = StackRecord::V2(FloatStack::from_ops(ops()).unwrap());
    assert_eq!(reference(&record), via_render(&record));
}

#[test]
fn the_reference_refuses_a_v1_record() {
    let source = LinearImage::from_srgb8(WIDTH, HEIGHT, &fixture()).unwrap();
    let v1 = StackRecord::V1(EditStack::from_ops([Op::Exposure(0.25)]).unwrap());
    assert!(matches!(
        render_linear_diagnostic(&v1, source, SOURCE_ID),
        Err(EditError::WrongRenderVersion { .. })
    ));
}

#[test]
#[should_panic(expected = "fixture too flat")]
fn a_flat_fixture_fails_the_guard() {
    let flat: Vec<u8> = [40u8, 80, 120, 255].repeat(64 * 64);
    assert_non_flat(&flat, 64, 64, LOSSLESS_MAE);
}

/// The hazard Q13 names: a flat image passes the oracle under a shift, and the
/// self-test is what says so.
#[test]
#[should_panic(expected = "proves nothing")]
fn a_flat_fixture_fails_the_shift_self_test() {
    let flat: Vec<u8> = [40u8, 80, 120, 255].repeat(64 * 64);
    assert_shift_fails(&flat, 64, 64, passes_lossless);
}

#[test]
fn energy_counts_rgb_and_ignores_alpha() {
    // R rises by 4 per column, nothing else moves. Alpha varies by row and must
    // not count: over three channels the horizontal energy is 4/3.
    let mut rgba = Vec::new();
    for y in 0..8u8 {
        for x in 0..8u8 {
            rgba.extend_from_slice(&[x * 4, 0, 0, y * 30]);
        }
    }
    let (horizontal, vertical) = axis_energy(&rgba, 8, 8);
    assert!((horizontal - 4.0 / 3.0).abs() < 1e-12, "got {horizontal}");
    assert_eq!(vertical, 0.0);
}
