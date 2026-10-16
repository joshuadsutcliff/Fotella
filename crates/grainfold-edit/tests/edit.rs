//! Integration tests for `grainfold-edit`.
//!
//! Three properties, matching the deliverable:
//!   1. Operations are bounded data: out-of-bounds values are rejected, and the
//!      bounds are exactly the ones the design implies for each op.
//!   2. The edit is non-destructive and recorded: `set` returns the original
//!      value and `restore` returns the stack to that value exactly.
//!   3. The stack round-trips through the lossless `.picasa.ini` writer in
//!      `grainfold-catalog` without disturbing Picasa's own keys.

use grainfold_catalog::PicasaIni;
use grainfold_edit::op::{CropRect, Op, OpKind, Rotate};
use grainfold_edit::{read_stack, write_stack, EditError, EditStack};

#[test]
fn scalar_ops_enforce_their_local_bounds() {
    // In-bounds values are accepted.
    assert!(Op::Exposure(2.0).validate().is_ok());
    assert!(Op::Exposure(-5.0).validate().is_ok());
    assert!(Op::Contrast(0.0).validate().is_ok());
    assert!(Op::Saturation(2.0).validate().is_ok());
    assert!(Op::WhiteBalance(-100.0).validate().is_ok());
    assert!(Op::Straighten(45.0).validate().is_ok());

    // Out-of-bounds values are rejected with the op named and the bound given.
    assert_eq!(
        Op::Exposure(6.0).validate(),
        Err(EditError::OutOfBounds { op: "exposure", value: 6.0, min: -5.0, max: 5.0 })
    );
    assert!(matches!(
        Op::Contrast(2.5).validate(),
        Err(EditError::OutOfBounds { op: "contrast", .. })
    ));
    assert!(matches!(
        Op::Straighten(90.0).validate(),
        Err(EditError::OutOfBounds { op: "straighten", .. })
    ));
    // NaN and infinity never pass a bound.
    assert!(Op::Saturation(f32::NAN).validate().is_err());
    assert!(Op::Exposure(f32::INFINITY).validate().is_err());
}

#[test]
fn bounds_table_matches_the_design_ranges() {
    assert_eq!(OpKind::Straighten.bounds().unwrap().identity, 0.0);
    assert_eq!(OpKind::Exposure.bounds().unwrap().identity, 0.0);
    assert_eq!(OpKind::Contrast.bounds().unwrap().identity, 1.0);
    assert_eq!(OpKind::Saturation.bounds().unwrap().identity, 1.0);
    assert_eq!(OpKind::WhiteBalance.bounds().unwrap().identity, 0.0);
    // Rotate and crop are not scalar and carry no numeric bound.
    assert!(OpKind::Rotate.bounds().is_none());
    assert!(OpKind::Crop.bounds().is_none());
}

#[test]
fn clamp_collapses_non_finite_to_identity_and_pins_the_range() {
    let b = OpKind::Contrast.bounds().unwrap();
    assert_eq!(b.clamp(5.0), 2.0, "above max pins to max");
    assert_eq!(b.clamp(-1.0), 0.0, "below min pins to min");
    assert_eq!(b.clamp(f32::NAN), 1.0, "NaN collapses to identity");
}

#[test]
fn crop_rectangle_validation() {
    assert!(CropRect { x: 0.1, y: 0.1, w: 0.5, h: 0.5 }.validate().is_ok());
    assert!(CropRect::FULL.validate().is_ok());
    assert!(CropRect::FULL.is_full());
    // Zero area, negative origin, and past-the-edge are all rejected.
    assert!(CropRect { x: 0.0, y: 0.0, w: 0.0, h: 0.5 }.validate().is_err());
    assert!(CropRect { x: -0.1, y: 0.0, w: 0.5, h: 0.5 }.validate().is_err());
    assert!(CropRect { x: 0.6, y: 0.0, w: 0.5, h: 0.5 }.validate().is_err());
    assert!(CropRect { x: f32::NAN, y: 0.0, w: 0.5, h: 0.5 }.validate().is_err());
}

#[test]
fn set_records_the_original_value_and_restore_is_lossless() {
    let mut stack = EditStack::new();

    // First set: slot was empty, so previous is None.
    let a = stack.set(Op::Exposure(1.5)).unwrap();
    assert_eq!(a.op, Op::Exposure(1.5));
    assert_eq!(a.previous, None);
    assert_eq!(stack.get(OpKind::Exposure), Some(Op::Exposure(1.5)));

    // Second set of the same kind: previous carries the original value.
    let b = stack.set(Op::Exposure(-2.0)).unwrap();
    assert_eq!(b.previous, Some(Op::Exposure(1.5)));
    assert_eq!(stack.get(OpKind::Exposure), Some(Op::Exposure(-2.0)));

    // Restore undoes exactly the last edit, back to the recorded original.
    stack.restore(&b).unwrap();
    assert_eq!(stack.get(OpKind::Exposure), Some(Op::Exposure(1.5)));

    // Restoring the first edit empties the slot (it was None before).
    stack.restore(&a).unwrap();
    assert_eq!(stack.get(OpKind::Exposure), None);
    assert!(stack.is_empty());
}

#[test]
fn setting_identity_clears_the_slot_so_a_reset_leaves_no_residue() {
    let mut stack = EditStack::new();
    stack.set(Op::Contrast(1.3)).unwrap();
    assert_eq!(stack.get(OpKind::Contrast), Some(Op::Contrast(1.3)));
    // Contrast identity is 1.0; setting it removes the op entirely.
    let applied = stack.set(Op::Contrast(1.0)).unwrap();
    assert_eq!(applied.previous, Some(Op::Contrast(1.3)));
    assert_eq!(stack.get(OpKind::Contrast), None);
    assert!(stack.is_empty());
}

#[test]
fn ops_are_returned_in_canonical_pipeline_order() {
    let mut stack = EditStack::new();
    // Insert out of order; geometry must come before tone/colour on read-back.
    stack.set(Op::Saturation(1.2)).unwrap();
    stack.set(Op::Rotate(Rotate::Cw90)).unwrap();
    stack.set(Op::Exposure(0.5)).unwrap();
    stack.set(Op::Crop(CropRect { x: 0.0, y: 0.0, w: 0.8, h: 0.8 })).unwrap();
    let kinds: Vec<OpKind> = stack.ops().iter().map(|o| o.kind()).collect();
    assert_eq!(
        kinds,
        vec![OpKind::Rotate, OpKind::Crop, OpKind::Exposure, OpKind::Saturation]
    );
}

#[test]
fn op_value_serialisation_round_trips_through_parse() {
    let cases = [
        Op::Rotate(Rotate::Cw270),
        Op::Crop(CropRect { x: 0.125, y: 0.25, w: 0.5, h: 0.5 }),
        Op::Straighten(-3.5),
        Op::Exposure(1.25),
        Op::Contrast(0.75),
        Op::WhiteBalance(40.0),
        Op::Saturation(1.5),
    ];
    for op in cases {
        let text = op.serialize_value();
        let back = Op::parse(op.kind(), &text).unwrap();
        assert_eq!(back, op, "round-trip of {op:?} via {text:?}");
    }
}

#[test]
fn parse_rejects_out_of_bounds_and_garbage() {
    assert!(Op::parse(OpKind::Exposure, "99").is_err());
    assert!(Op::parse(OpKind::Exposure, "not-a-number").is_err());
    assert!(Op::parse(OpKind::Crop, "rect(0,0,2,2)").is_err());
    assert!(Op::parse(OpKind::Crop, "rect(0,0,1)").is_err());
    assert!(Op::parse(OpKind::Rotate, "rotate(x)").is_err());
}

/// A realistic Picasa sidecar carrying Picasa's own keys plus an unknown key.
/// CRLF, as Picasa writes under Windows. The edit round-trip must never touch
/// any of these lines.
const SIDECAR: &str = "\
[encoding]\r\n\
utf8=1\r\n\
\r\n\
[IMG_0001.JPG]\r\n\
star=yes\r\n\
caption=Alfama rooftops\r\n\
rotate=rotate(1)\r\n\
backuphash=5f2e1a\r\n\
grainfold_future_key=keep_me\r\n";

#[test]
fn stack_round_trips_through_the_lossless_sidecar_writer() {
    let mut ini = PicasaIni::parse(SIDECAR);

    let mut stack = EditStack::new();
    stack.set(Op::Exposure(0.75)).unwrap();
    stack.set(Op::Crop(CropRect { x: 0.1, y: 0.1, w: 0.8, h: 0.8 })).unwrap();
    stack.set(Op::Rotate(Rotate::Cw90)).unwrap();

    write_stack(&mut ini, "IMG_0001.JPG", &stack);
    let out = ini.to_string_lossless();

    // Picasa's own keys and the unknown key are all untouched.
    assert!(out.contains("star=yes\r\n"));
    assert!(out.contains("caption=Alfama rooftops\r\n"));
    assert!(out.contains("rotate=rotate(1)\r\n"), "Picasa's own rotate key is left alone");
    assert!(out.contains("backuphash=5f2e1a\r\n"));
    assert!(out.contains("grainfold_future_key=keep_me\r\n"));

    // grainfold's edits are written under their own section.
    assert!(out.contains("[grainfold.edit:IMG_0001.JPG]\r\n"));
    assert!(out.contains("exposure=0.75\r\n"));
    assert!(out.contains("crop=rect(0.1,0.1,0.8,0.8)\r\n"));
    assert!(out.contains("rotate=rotate(1)\r\n"));

    // Reading the stack back reproduces it exactly.
    let reparsed = PicasaIni::parse(&out);
    let back = read_stack(&reparsed, "IMG_0001.JPG").unwrap();
    assert_eq!(back, stack);
}

#[test]
fn writing_an_empty_stack_is_a_byte_exact_no_op() {
    let ini = PicasaIni::parse(SIDECAR);
    let mut ini2 = ini.clone();
    write_stack(&mut ini2, "IMG_0001.JPG", &EditStack::new());
    assert_eq!(
        ini2.to_string_lossless(),
        SIDECAR,
        "no edits means no grainfold keys and no change to the sidecar"
    );
}

#[test]
fn clearing_an_edit_removes_only_grainfold_keys_from_the_sidecar() {
    let mut ini = PicasaIni::parse(SIDECAR);
    let mut stack = EditStack::new();
    stack.set(Op::Exposure(0.75)).unwrap();
    stack.set(Op::Saturation(1.4)).unwrap();
    write_stack(&mut ini, "IMG_0001.JPG", &stack);
    assert!(ini.to_string_lossless().contains("exposure=0.75"));
    assert!(ini.to_string_lossless().contains("saturation=1.4"));

    // Undo the saturation edit, keep exposure, write again.
    stack.clear(OpKind::Saturation);
    write_stack(&mut ini, "IMG_0001.JPG", &stack);
    let out = ini.to_string_lossless();
    assert!(out.contains("exposure=0.75"), "kept edit survives");
    assert!(!out.contains("saturation="), "cleared edit leaves no dangling key");

    // Reset the whole stack: grainfold keys vanish, Picasa keys remain.
    stack.reset();
    write_stack(&mut ini, "IMG_0001.JPG", &stack);
    let out = ini.to_string_lossless();
    assert!(!out.contains("exposure="), "reset clears all grainfold edits");
    assert!(out.contains("star=yes"), "Picasa keys are never touched");
    assert!(out.contains("grainfold_future_key=keep_me"));
}

#[test]
fn an_unknown_key_inside_the_grainfold_section_is_preserved_on_read() {
    // A future grainfold version wrote a key this build does not model.
    let sidecar = "\
[grainfold.edit:IMG_0001.JPG]\r\n\
exposure=0.5\r\n\
vignette=0.3\r\n";
    let ini = PicasaIni::parse(sidecar);
    // read_stack ignores vignette rather than erroring on it.
    let stack = read_stack(&ini, "IMG_0001.JPG").unwrap();
    assert_eq!(stack.get(OpKind::Exposure), Some(Op::Exposure(0.5)));
    // And the lossless writer still has it.
    assert!(ini.to_string_lossless().contains("vignette=0.3"));
}
