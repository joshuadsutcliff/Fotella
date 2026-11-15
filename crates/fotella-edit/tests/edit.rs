//! Integration tests for `fotella-edit`.
//!
//! Three properties, matching the deliverable:
//!   1. Operations are bounded data: out-of-bounds values are rejected, and the
//!      bounds are exactly the ones the design implies for each op.
//!   2. The edit is non-destructive and recorded: `set` returns the original
//!      value and `restore` returns the stack to that value exactly.
//!   3. The stack round-trips through the lossless legacy sidecar writer in
//!      `fotella-catalog` without disturbing the legacy app's own keys.

use fotella_catalog::LosslessIni;
use fotella_edit::op::{CropRect, Op, OpKind, Rotate};
use fotella_edit::{read_stack, write_stack, EditError, EditStack};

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
        Err(EditError::OutOfBounds {
            op: "exposure",
            value: 6.0,
            min: -5.0,
            max: 5.0
        })
    );
    assert!(matches!(
        Op::Contrast(2.5).validate(),
        Err(EditError::OutOfBounds { op: "contrast", .. })
    ));
    assert!(matches!(
        Op::Straighten(90.0).validate(),
        Err(EditError::OutOfBounds {
            op: "straighten",
            ..
        })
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
    assert!(CropRect {
        x: 0.1,
        y: 0.1,
        w: 0.5,
        h: 0.5
    }
    .validate()
    .is_ok());
    assert!(CropRect::FULL.validate().is_ok());
    assert!(CropRect::FULL.is_full());
    // Zero area, negative origin, and past-the-edge are all rejected.
    assert!(CropRect {
        x: 0.0,
        y: 0.0,
        w: 0.0,
        h: 0.5
    }
    .validate()
    .is_err());
    assert!(CropRect {
        x: -0.1,
        y: 0.0,
        w: 0.5,
        h: 0.5
    }
    .validate()
    .is_err());
    assert!(CropRect {
        x: 0.6,
        y: 0.0,
        w: 0.5,
        h: 0.5
    }
    .validate()
    .is_err());
    assert!(CropRect {
        x: f32::NAN,
        y: 0.0,
        w: 0.5,
        h: 0.5
    }
    .validate()
    .is_err());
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
    stack
        .set(Op::Crop(CropRect {
            x: 0.0,
            y: 0.0,
            w: 0.8,
            h: 0.8,
        }))
        .unwrap();
    let kinds: Vec<OpKind> = stack.ops().iter().map(|o| o.kind()).collect();
    assert_eq!(
        kinds,
        vec![
            OpKind::Rotate,
            OpKind::Crop,
            OpKind::Exposure,
            OpKind::Saturation
        ]
    );
}

#[test]
fn op_value_serialisation_round_trips_through_parse() {
    let cases = [
        Op::Rotate(Rotate::Cw270),
        Op::Crop(CropRect {
            x: 0.125,
            y: 0.25,
            w: 0.5,
            h: 0.5,
        }),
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

/// A realistic legacy app sidecar carrying the legacy app's own keys plus an unknown key.
/// CRLF, as the legacy app writes under Windows. The edit round-trip must never touch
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
fotella_future_key=keep_me\r\n";

#[test]
fn stack_round_trips_through_the_lossless_sidecar_writer() {
    let mut ini = LosslessIni::parse(SIDECAR);

    let mut stack = EditStack::new();
    stack.set(Op::Exposure(0.75)).unwrap();
    stack
        .set(Op::Crop(CropRect {
            x: 0.1,
            y: 0.1,
            w: 0.8,
            h: 0.8,
        }))
        .unwrap();
    stack.set(Op::Rotate(Rotate::Cw90)).unwrap();

    write_stack(&mut ini, "IMG_0001.JPG", &stack);
    let out = ini.to_string_lossless();

    // the legacy app's own keys and the unknown key are all untouched.
    assert!(out.contains("star=yes\r\n"));
    assert!(out.contains("caption=Alfama rooftops\r\n"));
    assert!(
        out.contains("rotate=rotate(1)\r\n"),
        "the legacy app's own rotate key is left alone"
    );
    assert!(out.contains("backuphash=5f2e1a\r\n"));
    assert!(out.contains("fotella_future_key=keep_me\r\n"));

    // fotella's edits are written under their own section.
    assert!(out.contains("[fotella.edit:IMG_0001.JPG]\r\n"));
    assert!(out.contains("exposure=0.75\r\n"));
    assert!(out.contains("crop=rect(0.1,0.1,0.8,0.8)\r\n"));
    assert!(out.contains("rotate=rotate(1)\r\n"));

    // Reading the stack back reproduces it exactly.
    let reparsed = LosslessIni::parse(&out);
    let back = read_stack(&reparsed, "IMG_0001.JPG").unwrap();
    assert_eq!(back, stack);
}

#[test]
fn writing_an_empty_stack_is_a_byte_exact_no_op() {
    let ini = LosslessIni::parse(SIDECAR);
    let mut ini2 = ini.clone();
    write_stack(&mut ini2, "IMG_0001.JPG", &EditStack::new());
    assert_eq!(
        ini2.to_string_lossless(),
        SIDECAR,
        "no edits means no fotella keys and no change to the sidecar"
    );
}

#[test]
fn clearing_an_edit_removes_only_fotella_keys_from_the_sidecar() {
    let mut ini = LosslessIni::parse(SIDECAR);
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
    assert!(
        !out.contains("saturation="),
        "cleared edit leaves no dangling key"
    );

    // Reset the whole stack: fotella keys vanish, the legacy app keys remain.
    stack.reset();
    write_stack(&mut ini, "IMG_0001.JPG", &stack);
    let out = ini.to_string_lossless();
    assert!(!out.contains("exposure="), "reset clears all fotella edits");
    assert!(
        out.contains("star=yes"),
        "the legacy app keys are never touched"
    );
    assert!(out.contains("fotella_future_key=keep_me"));
}

#[test]
fn emptying_fotellas_section_removes_its_header_but_leaves_legacy_untouched() {
    // One edit, persisted: both the edit header and the undo header appear.
    let mut ini = LosslessIni::parse(SIDECAR);
    let mut stack = EditStack::new();
    stack.set(Op::Exposure(0.75)).unwrap();
    write_stack(&mut ini, "IMG_0001.JPG", &stack);
    let out = ini.to_string_lossless();
    assert!(
        out.contains("[fotella.edit:IMG_0001.JPG]"),
        "edit header present with a key"
    );
    assert!(
        out.contains("[fotella.undo:IMG_0001.JPG]"),
        "undo header present with a key"
    );

    // Undo the only edit and persist again. The edit section is now empty and
    // the undo journal is empty, so both headers are removed. The redo stack
    // now holds the undone edit, so its header is kept.
    stack.undo().unwrap();
    write_stack(&mut ini, "IMG_0001.JPG", &stack);
    let out = ini.to_string_lossless();
    assert!(
        !out.contains("[fotella.edit:IMG_0001.JPG]"),
        "empty edit header removed"
    );
    assert!(
        !out.contains("[fotella.undo:IMG_0001.JPG]"),
        "empty undo header removed"
    );
    assert!(
        out.contains("[fotella.redo:IMG_0001.JPG]"),
        "redo header kept while it has a key"
    );

    // the legacy app's own keys and the unknown key are all present and intact.
    assert!(out.contains("star=yes"), "the legacy app keys untouched");
    assert!(out.contains("caption=Alfama rooftops"));
    assert!(out.contains("rotate=rotate(1)"));
    assert!(
        out.contains("fotella_future_key=keep_me"),
        "unknown key untouched"
    );

    // Redo the edit, then undo it and apply a fresh edit so the redo stack is
    // cleared. Undo that edit too, then drain the journal. With journal and
    // redo both empty and no ops, every fotella header must be gone.
    stack.redo().unwrap(); // exposure back, redo empty, journal has it
    stack.undo().unwrap(); // exposure gone, redo has it, journal empty
    stack.set(Op::Contrast(1.2)).unwrap(); // a new edit clears the redo stack
    stack.undo().unwrap(); // contrast gone, redo has it, journal empty
    stack.redo().unwrap(); // contrast back, redo empty, journal has it
    stack.undo().unwrap(); // contrast gone, redo has it, journal empty
                           // One last new edit clears redo, then undo leaves journal empty with redo
                           // holding a single entry; a final new edit plus reset is the clean drain.
    stack.set(Op::Saturation(1.1)).unwrap(); // clears redo
    stack.undo().unwrap(); // saturation gone, redo has it, journal empty
    stack.set(Op::WhiteBalance(10.0)).unwrap(); // clears redo, journal has it
    stack.undo().unwrap(); // wb gone, redo has it, journal empty
                           // At this point ops empty, journal empty, redo has one entry (wb). Persist
                           // and confirm edit+undo headers absent, redo header present, the legacy app intact.
    write_stack(&mut ini, "IMG_0001.JPG", &stack);
    let out = ini.to_string_lossless();
    assert!(
        !out.contains("[fotella.edit:IMG_0001.JPG]"),
        "no empty edit header lingers"
    );
    assert!(
        !out.contains("[fotella.undo:IMG_0001.JPG]"),
        "no empty undo header lingers"
    );
    assert!(
        out.contains("[fotella.redo:IMG_0001.JPG]"),
        "redo header present while non-empty"
    );
    assert!(
        out.contains("star=yes"),
        "the legacy app keys still present after churn"
    );
    assert!(out.contains("fotella_future_key=keep_me"));
}

#[test]
fn an_unknown_key_inside_the_fotella_section_is_preserved_on_read() {
    // A future fotella version wrote a key this build does not model.
    let sidecar = "\
[fotella.edit:IMG_0001.JPG]\r\n\
exposure=0.5\r\n\
holga=0.3\r\n";
    let ini = LosslessIni::parse(sidecar);
    // read_stack ignores holga rather than erroring on it.
    let stack = read_stack(&ini, "IMG_0001.JPG").unwrap();
    assert_eq!(stack.get(OpKind::Exposure), Some(Op::Exposure(0.5)));
    // And the lossless writer still has it.
    assert!(ini.to_string_lossless().contains("holga=0.3"));
}

// ---- Durable undo across a simulated restart ----

/// The round-4 decision-1 property: an edit and its undo history survive an app
/// restart. We apply an op, persist the stack to a sidecar, drop *all*
/// in-memory state (the stack and the Applied record), reload only from the
/// sidecar text, and then successfully undo using the reloaded stack's own
/// journal. No in-memory handle is carried across the "restart".
#[test]
fn undo_survives_a_persist_drop_reload_cycle() {
    // Session one: edit exposure, persist to the sidecar, then throw the stack
    // away entirely. The only thing that crosses the restart is the ini text.
    let sidecar_text = {
        let mut ini = LosslessIni::parse(SIDECAR);
        let mut stack = EditStack::new();
        stack.set(Op::Exposure(0.75)).unwrap();
        assert_eq!(stack.get(OpKind::Exposure), Some(Op::Exposure(0.75)));
        assert_eq!(stack.journal().len(), 1, "the edit was journalled");
        write_stack(&mut ini, "IMG_0001.JPG", &stack);
        let out = ini.to_string_lossless();
        // The journal is persisted in its own section beside the edit state.
        assert!(
            out.contains("[fotella.undo:IMG_0001.JPG]\r\n"),
            "undo section written"
        );
        assert!(out.contains("exposure=0.75\r\n"), "edit state written");
        out
        // `ini` and `stack` are dropped here: no in-memory undo state remains.
    };

    // Session two: a fresh process parses the sidecar from scratch.
    let ini = LosslessIni::parse(&sidecar_text);
    let mut reloaded = read_stack(&ini, "IMG_0001.JPG").unwrap();

    // The edit is still there after the restart.
    assert_eq!(reloaded.get(OpKind::Exposure), Some(Op::Exposure(0.75)));
    // And so is the undo history: the journal was restored from the sidecar.
    assert_eq!(reloaded.journal().len(), 1, "journal restored after reload");

    // Undo now works using only the reloaded stack's own durable journal.
    let undone = reloaded.undo().unwrap();
    assert_eq!(
        undone.as_ref().map(|entry| entry.applied()),
        Some(
            &[fotella_edit::Applied {
                op: Op::Exposure(0.75),
                previous: None,
            }][..]
        )
    );
    assert_eq!(
        reloaded.get(OpKind::Exposure),
        None,
        "undo removed the edit"
    );
    assert!(
        reloaded.journal_is_empty(),
        "journal is empty after undoing its only entry"
    );

    // A second undo is a no-op: nothing left to undo.
    assert_eq!(reloaded.undo().unwrap(), None);
}

/// A multi-step journal survives the reload with its chronology intact, and
/// undo peels edits back in reverse order exactly as it would in one session.
#[test]
fn a_multi_step_journal_round_trips_and_undoes_in_order() {
    let mut ini = LosslessIni::parse(SIDECAR);
    let mut stack = EditStack::new();
    stack.set(Op::Exposure(0.5)).unwrap();
    stack.set(Op::Exposure(1.5)).unwrap(); // replaces, previous = 0.5
    stack.set(Op::Saturation(1.4)).unwrap();
    write_stack(&mut ini, "IMG_0001.JPG", &stack);

    // Drop and reload.
    let out = ini.to_string_lossless();
    let reparsed = LosslessIni::parse(&out);
    let mut reloaded = read_stack(&reparsed, "IMG_0001.JPG").unwrap();
    assert_eq!(reloaded, stack, "full stack incl. journal round-trips");
    assert_eq!(reloaded.journal().len(), 3);

    // Undo the saturation (most recent), then the exposure change (1.5 -> 0.5).
    reloaded.undo().unwrap();
    assert_eq!(reloaded.get(OpKind::Saturation), None);
    assert_eq!(reloaded.get(OpKind::Exposure), Some(Op::Exposure(1.5)));
    reloaded.undo().unwrap();
    assert_eq!(reloaded.get(OpKind::Exposure), Some(Op::Exposure(0.5)));
    reloaded.undo().unwrap();
    assert_eq!(reloaded.get(OpKind::Exposure), None, "back to original");
    assert!(reloaded.is_empty());
}

// ---- Redo: the counterpart of undo (round-5 decision) ----

/// Undo followed by redo restores the edit exactly, and the stacks move the
/// record between journal and redo as expected.
#[test]
fn undo_then_redo_restores_the_edit() {
    let mut stack = EditStack::new();
    stack.set(Op::Exposure(1.5)).unwrap();
    assert_eq!(stack.get(OpKind::Exposure), Some(Op::Exposure(1.5)));

    // Undo removes the edit and parks it on the redo stack.
    let undone = stack.undo().unwrap();
    assert_eq!(
        undone.as_ref().map(|entry| entry.applied()),
        Some(
            &[fotella_edit::Applied {
                op: Op::Exposure(1.5),
                previous: None,
            }][..]
        )
    );
    assert_eq!(stack.get(OpKind::Exposure), None, "undo removed the edit");
    assert_eq!(
        stack.redo_stack().len(),
        1,
        "undone edit is on the redo stack"
    );
    assert!(stack.journal_is_empty(), "journal emptied by the undo");

    // Redo re-applies it and moves the record back onto the journal.
    let redone = stack.redo().unwrap();
    assert_eq!(
        redone.as_ref().map(|entry| entry.applied()),
        Some(
            &[fotella_edit::Applied {
                op: Op::Exposure(1.5),
                previous: None,
            }][..]
        )
    );
    assert_eq!(
        stack.get(OpKind::Exposure),
        Some(Op::Exposure(1.5)),
        "redo restored the edit"
    );
    assert!(stack.redo_is_empty(), "redo stack consumed");
    assert_eq!(stack.journal().len(), 1, "record returned to the journal");

    // A second redo is a no-op: nothing left to redo.
    assert_eq!(stack.redo().unwrap(), None);
}

/// Applying a new edit clears the redo history, so a redo cannot land on top
/// of an unrelated change.
#[test]
fn a_new_edit_clears_redo_so_redo_after_it_does_nothing() {
    let mut stack = EditStack::new();
    stack.set(Op::Exposure(1.0)).unwrap();
    stack.undo().unwrap();
    assert_eq!(stack.redo_stack().len(), 1, "the undone edit is redoable");

    // A brand new edit invalidates the undone history.
    stack.set(Op::Saturation(1.3)).unwrap();
    assert!(stack.redo_is_empty(), "a new edit cleared the redo stack");

    // Redo now does nothing, and the new edit is untouched.
    assert_eq!(
        stack.redo().unwrap(),
        None,
        "nothing to redo after a new edit"
    );
    assert_eq!(stack.get(OpKind::Saturation), Some(Op::Saturation(1.3)));
    assert_eq!(
        stack.get(OpKind::Exposure),
        None,
        "the cleared edit does not come back"
    );
}

/// A three-step undo then three-step redo restores the original edit sequence
/// in order, proving redo walks the undone history back up exactly.
#[test]
fn three_step_undo_then_three_step_redo_restores_state_in_order() {
    let mut stack = EditStack::new();
    stack.set(Op::Exposure(0.5)).unwrap();
    stack.set(Op::Contrast(1.5)).unwrap();
    stack.set(Op::Saturation(1.4)).unwrap();

    let goal = stack.clone();

    // Undo all three, most recent first.
    stack.undo().unwrap(); // saturation
    stack.undo().unwrap(); // contrast
    stack.undo().unwrap(); // exposure
    assert!(stack.is_empty(), "three undos return to the original image");
    assert_eq!(stack.redo_stack().len(), 3);

    // Redo all three: they come back in the original application order.
    stack.redo().unwrap(); // exposure first
    assert_eq!(stack.get(OpKind::Exposure), Some(Op::Exposure(0.5)));
    assert_eq!(
        stack.get(OpKind::Contrast),
        None,
        "later edits not yet redone"
    );
    stack.redo().unwrap(); // contrast
    assert_eq!(stack.get(OpKind::Contrast), Some(Op::Contrast(1.5)));
    stack.redo().unwrap(); // saturation
    assert_eq!(stack.get(OpKind::Saturation), Some(Op::Saturation(1.4)));

    // The full stack, including the restored journal, matches the start state.
    assert_eq!(stack, goal, "three undos then three redos is the identity");
    assert!(stack.redo_is_empty());
}

/// Redo survives a persist-drop-reload cycle: undo in session one, persist,
/// drop all in-memory state, reload only from the sidecar text, and redo still
/// works using the reloaded stack's own restored redo stack.
#[test]
fn redo_survives_a_persist_drop_reload_cycle() {
    // Session one: two edits, then undo the second, then persist.
    let sidecar_text = {
        let mut ini = LosslessIni::parse(SIDECAR);
        let mut stack = EditStack::new();
        stack.set(Op::Exposure(0.75)).unwrap();
        stack.set(Op::Saturation(1.4)).unwrap();
        stack.undo().unwrap(); // undo the saturation; it is now redoable
        assert_eq!(stack.get(OpKind::Saturation), None);
        assert_eq!(
            stack.redo_stack().len(),
            1,
            "saturation is on the redo stack"
        );

        write_stack(&mut ini, "IMG_0001.JPG", &stack);
        let out = ini.to_string_lossless();
        assert!(
            out.contains("[fotella.redo:IMG_0001.JPG]\r\n"),
            "redo section written"
        );
        out
        // `ini` and `stack` dropped: nothing in-memory crosses the restart.
    };

    // Session two: reload from the sidecar text alone.
    let ini = LosslessIni::parse(&sidecar_text);
    let mut reloaded = read_stack(&ini, "IMG_0001.JPG").unwrap();
    assert_eq!(
        reloaded.get(OpKind::Exposure),
        Some(Op::Exposure(0.75)),
        "kept edit survives"
    );
    assert_eq!(
        reloaded.get(OpKind::Saturation),
        None,
        "undone edit still undone after restart"
    );
    assert_eq!(
        reloaded.redo_stack().len(),
        1,
        "redo stack restored from the sidecar"
    );

    // Redo now works using only the reloaded stack's own durable redo stack.
    let redone = reloaded.redo().unwrap();
    assert_eq!(
        redone.as_ref().map(|entry| entry.applied()),
        Some(
            &[fotella_edit::Applied {
                op: Op::Saturation(1.4),
                previous: None,
            }][..]
        )
    );
    assert_eq!(
        reloaded.get(OpKind::Saturation),
        Some(Op::Saturation(1.4)),
        "redo restored the edit after restart"
    );
    assert!(reloaded.redo_is_empty(), "redo stack consumed");
}

// ---- Render: apply the stack to pixels ----

use fotella_edit::apply;

/// Build a small asymmetric RGBA8 gradient so geometry changes are detectable.
fn gradient(w: u32, h: u32) -> Vec<u8> {
    let mut buf = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            buf.push((x * 10 + 1) as u8);
            buf.push((y * 10 + 1) as u8);
            buf.push(100);
            buf.push(255);
        }
    }
    buf
}

#[test]
fn a_no_op_stack_is_the_identity() {
    let (w, h) = (6, 4);
    let src = gradient(w, h);
    let (ow, oh, out) = apply(&EditStack::new(), w, h, &src, 0);
    assert_eq!((ow, oh), (w, h), "no-op keeps dimensions");
    assert_eq!(out, src, "no-op returns the input pixels unchanged");
}

#[test]
fn rotate_90_and_270_swap_dimensions_180_keeps_them() {
    let (w, h) = (6, 4);
    let src = gradient(w, h);

    let mut s90 = EditStack::new();
    s90.set(Op::Rotate(Rotate::Cw90)).unwrap();
    let (w90, h90, _) = apply(&s90, w, h, &src, 0);
    assert_eq!((w90, h90), (h, w), "90 degrees swaps width and height");

    let mut s180 = EditStack::new();
    s180.set(Op::Rotate(Rotate::Cw180)).unwrap();
    let (w180, h180, b180) = apply(&s180, w, h, &src, 0);
    assert_eq!((w180, h180), (w, h), "180 degrees keeps dimensions");

    let mut s270 = EditStack::new();
    s270.set(Op::Rotate(Rotate::Cw270)).unwrap();
    let (w270, h270, _) = apply(&s270, w, h, &src, 0);
    assert_eq!((w270, h270), (h, w), "270 degrees swaps width and height");

    // 180 twice is the identity, proving the remap is exact, not merely sized.
    let (_, _, back) = apply(&s180, w180, h180, &b180, 0);
    assert_eq!(back, src, "rotating 180 twice returns the original pixels");

    // The top-left of a 90-degree rotate is the source's bottom-left corner.
    let (rw, _rh, r90) = apply(&s90, w, h, &src, 0);
    let bottom_left = {
        let i = (((h - 1) * w) * 4) as usize;
        &src[i..i + 4]
    };
    assert_eq!(
        &r90[0..4],
        bottom_left,
        "Cw90 top-left is the source bottom-left"
    );
    assert_eq!(rw, h);
}

#[test]
fn crop_changes_dimensions_to_the_cropped_rectangle() {
    let (w, h) = (10, 10);
    let src = gradient(w, h);
    let mut stack = EditStack::new();
    // Crop the centre half: (0.25,0.25) size (0.5,0.5) -> 5x5 of a 10x10 image.
    stack
        .set(Op::Crop(CropRect {
            x: 0.25,
            y: 0.25,
            w: 0.5,
            h: 0.5,
        }))
        .unwrap();
    let (cw, ch, out) = apply(&stack, w, h, &src, 0);
    assert_eq!((cw, ch), (5, 5), "crop shrinks to the cropped rectangle");
    assert_eq!(out.len() as u32, cw * ch * 4);
    // Top-left of the crop is source pixel (3, 3) because 0.25*10 rounds to 3
    // (round-half-to-even on .5 lands differently, so assert the actual mapping).
    let sx = (0.25f32 * 10.0).round() as u32;
    let sy = (0.25f32 * 10.0).round() as u32;
    let si = ((sy * w + sx) * 4) as usize;
    assert_eq!(
        &out[0..4],
        &src[si..si + 4],
        "crop origin maps to the right source pixel"
    );
}

/// The four corner pixels of an RGBA8 buffer, top-left first.
fn corners(buf: &[u8], w: u32, h: u32) -> [[u8; 4]; 4] {
    let at = |x: u32, y: u32| {
        let i = ((y * w + x) * 4) as usize;
        [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
    };
    [at(0, 0), at(w - 1, 0), at(0, h - 1), at(w - 1, h - 1)]
}

/// A fresh edit starts at render version 4 (the app builds the first stack with
/// the parity flag). Straighten keeps the frame size and zooms the rotated
/// photo to fill it, so no corner is black or transparent, at either sign.
#[test]
fn straighten_keeps_the_size_and_fills_every_corner() {
    let (w, h) = (20, 10);
    let src = gradient(w, h);
    for deg in [15.0, -15.0, 5.85, -5.85] {
        let mut stack = EditStack::new().with_parity(true);
        stack.set(Op::Straighten(deg)).unwrap();
        let (sw, sh, out) = apply(&stack, w, h, &src, 0);
        assert_eq!((sw, sh), (w, h), "straighten {deg} keeps the input size");
        assert_eq!(out.len() as u32, sw * sh * 4);
        for (i, px) in corners(&out, sw, sh).iter().enumerate() {
            assert_eq!(px[3], 255, "corner {i} is opaque at {deg}: {px:?}");
            assert!(
                px[..3] != [0, 0, 0],
                "corner {i} is not black at {deg}: {px:?}"
            );
        }
    }
}

/// Version 1 sidecars keep the old behaviour: the canvas grows to the rotated
/// bounding box and the exposed corners stay transparent.
#[test]
fn v1_straighten_grows_the_canvas_to_the_rotated_bounding_box() {
    let (w, h) = (20, 10);
    let src = gradient(w, h);
    let mut stack = EditStack::new();
    assert!(!stack.parity());
    stack.set(Op::Straighten(15.0)).unwrap();
    let (sw, sh, out) = apply(&stack, w, h, &src, 0);
    assert!(
        sw >= w && sh >= h,
        "straighten grows the canvas: {sw}x{sh} vs {w}x{h}"
    );
    assert_eq!(out.len() as u32, sw * sh * 4);
    // A corner the source cannot cover is transparent fill.
    assert_eq!(out[3], 0, "exposed corner is transparent after straighten");
}

#[test]
fn tone_and_colour_ops_change_pixels_without_resizing() {
    let (w, h) = (8, 8);
    let src = gradient(w, h);

    for op in [
        Op::Exposure(1.0),
        Op::Contrast(1.5),
        Op::WhiteBalance(80.0),
        Op::Saturation(0.0),
    ] {
        let mut stack = EditStack::new();
        stack.set(op.clone()).unwrap();
        let (ow, oh, out) = apply(&stack, w, h, &src, 0);
        assert_eq!((ow, oh), (w, h), "{op:?} must not resize");
        assert_ne!(out, src, "{op:?} must change at least some pixels");
    }

    // Exposure +1 stop doubles a mid value and saturates a bright one.
    let mut expo = EditStack::new();
    expo.set(Op::Exposure(1.0)).unwrap();
    let (_, _, out) = apply(&expo, w, h, &src, 0);
    // src pixel (1,0) red is 1*10+1 = 11; doubled -> 22. Pixel (1,0) is index
    // 1, so its red byte is at offset 4 in the RGBA buffer.
    let i = 4usize;
    assert_eq!(out[i], 22, "exposure +1 stop doubles the red channel");

    // Saturation 0 makes every channel equal the pixel's luma (greyscale).
    let mut desat = EditStack::new();
    desat.set(Op::Saturation(0.0)).unwrap();
    let (_, _, g) = apply(&desat, w, h, &src, 0);
    for px in g.as_chunks::<4>().0 {
        assert_eq!(px[0], px[1], "greyscale: R == G");
        assert_eq!(px[1], px[2], "greyscale: G == B");
    }
}

#[test]
fn geometry_runs_before_tone_so_crop_then_rotate_compose() {
    // A stack with crop + rotate + exposure applies geometry first (rotate then
    // crop per canonical order) then tone, and the result is sized by the
    // geometry alone.
    let (w, h) = (12, 8);
    let src = gradient(w, h);
    let mut stack = EditStack::new();
    stack.set(Op::Rotate(Rotate::Cw90)).unwrap(); // 12x8 -> 8x12
    stack
        .set(Op::Crop(CropRect {
            x: 0.0,
            y: 0.0,
            w: 0.5,
            h: 0.5,
        }))
        .unwrap(); // -> 4x6
    stack.set(Op::Exposure(0.0)).unwrap(); // identity, dropped by the stack
    let (ow, oh, out) = apply(&stack, w, h, &src, 0);
    assert_eq!((ow, oh), (4, 6), "rotate then crop: 12x8 -> 8x12 -> 4x6");
    assert_eq!(out.len() as u32, ow * oh * 4);
}

#[test]
fn apply_is_safe_on_a_mismatched_buffer() {
    // A buffer whose length does not match the dimensions is returned as-is
    // rather than panicking, so a bad caller cannot crash the render.
    let stack = {
        let mut s = EditStack::new();
        s.set(Op::Rotate(Rotate::Cw90)).unwrap();
        s
    };
    let (ow, oh, out) = apply(&stack, 4, 4, &[0u8; 10], 0);
    assert_eq!((ow, oh), (4, 4));
    assert_eq!(out, vec![0u8; 10]);
}

// ---- Per-photo strip mark persistence (round-7 decision 2) ----
//
// The strip mark is a per-photo privacy fact, not a per-session one, so it must
// survive the app closing. It persists as `export_metadata=strip` inside the
// existing `[fotella.edit:<file>]` section; absence means carry, and we never
// write a `keep`.

use fotella_edit::{ExportMetadata, EXPORT_METADATA_KEY};

#[test]
fn marking_a_photo_writes_exactly_the_expected_strip_line_and_stays_crlf() {
    // No prior edits at all: a bare sidecar, then a strip mark on its own.
    let mut ini = LosslessIni::parse(SIDECAR);
    let mut stack = EditStack::new();
    assert_eq!(
        stack.export_metadata(),
        ExportMetadata::Carry,
        "default is carry"
    );
    assert!(!stack.is_strip_marked());

    stack.set_export_metadata(ExportMetadata::Strip);
    assert!(stack.is_strip_marked());
    write_stack(&mut ini, "IMG_0001.JPG", &stack);
    let out = ini.to_string_lossless();

    // The mark lives inside the edit section, keyed exactly as specified, and
    // the sidecar is still CRLF (that decision is closed).
    assert!(
        out.contains("[fotella.edit:IMG_0001.JPG]\r\n"),
        "edit header present"
    );
    assert!(
        out.contains(&format!("{EXPORT_METADATA_KEY}=strip\r\n")),
        "the strip mark is written as export_metadata=strip with a CRLF:\n{out}"
    );
    assert!(!out.contains('\n') || out.contains("\r\n"), "no lone LF");
    assert!(
        !out.replace("\r\n", "").contains('\n'),
        "every newline is a CRLF"
    );

    // the legacy app's own keys are untouched by the mark.
    assert!(out.contains("star=yes\r\n"));
    assert!(out.contains("caption=Alfama rooftops\r\n"));
    assert!(out.contains("fotella_future_key=keep_me\r\n"));

    // It reads back as a strip mark.
    let reparsed = LosslessIni::parse(&out);
    let back = read_stack(&reparsed, "IMG_0001.JPG").unwrap();
    assert_eq!(back.export_metadata(), ExportMetadata::Strip);
    assert_eq!(back, stack, "a persist/reload round-trip is exact");
}

#[test]
fn unmarking_removes_the_key_rather_than_writing_keep() {
    let mut ini = LosslessIni::parse(SIDECAR);
    let mut stack = EditStack::new();
    stack.set_export_metadata(ExportMetadata::Strip);
    write_stack(&mut ini, "IMG_0001.JPG", &stack);
    assert!(ini.to_string_lossless().contains("export_metadata=strip"));

    // Unmark: back to carry. The key must be gone, and no `keep` written.
    stack.set_export_metadata(ExportMetadata::Carry);
    write_stack(&mut ini, "IMG_0001.JPG", &stack);
    let out = ini.to_string_lossless();
    assert!(
        !out.contains("export_metadata"),
        "the key is removed, not left dangling:\n{out}"
    );
    assert!(
        !out.contains("export_metadata=keep"),
        "we never write export_metadata=keep"
    );

    // With no ops and no mark, the empty edit header is gone too.
    assert!(
        !out.contains("[fotella.edit:IMG_0001.JPG]"),
        "empty edit header removed"
    );
    // the legacy app keys survive the churn.
    assert!(out.contains("star=yes\r\n"));
    assert!(out.contains("fotella_future_key=keep_me\r\n"));

    let back = read_stack(&LosslessIni::parse(&out), "IMG_0001.JPG").unwrap();
    assert_eq!(back.export_metadata(), ExportMetadata::Carry);
}

#[test]
fn a_never_marked_photo_leaves_the_sidecar_byte_exact() {
    // Opening a folder and doing nothing must not modify any sidecar: a stack
    // that was never marked and never edited writes nothing.
    let ini = LosslessIni::parse(SIDECAR);
    let mut ini2 = ini.clone();
    let stack = read_stack(&ini, "IMG_0001.JPG").unwrap();
    assert_eq!(
        stack.export_metadata(),
        ExportMetadata::Carry,
        "absence reads as carry"
    );
    write_stack(&mut ini2, "IMG_0001.JPG", &stack);
    let out = ini2.to_string_lossless();
    assert_eq!(
        out, SIDECAR,
        "no mark means no export_metadata key and no change"
    );
    assert!(
        !out.contains("export_metadata"),
        "no key appears for an unmarked photo"
    );
}

#[test]
fn the_strip_mark_survives_a_persist_drop_reload_cycle() {
    // Session one: mark, persist, throw away all in-memory state.
    let sidecar_text = {
        let mut ini = LosslessIni::parse(SIDECAR);
        let mut stack = EditStack::new();
        stack.set(Op::Exposure(0.5)).unwrap();
        stack.set_export_metadata(ExportMetadata::Strip);
        write_stack(&mut ini, "IMG_0001.JPG", &stack);
        let out = ini.to_string_lossless();
        assert!(out.contains("export_metadata=strip\r\n"));
        out
        // `ini` and `stack` dropped here.
    };

    // Session two (a fresh "process"): reload only from the sidecar text.
    let reloaded = read_stack(&LosslessIni::parse(&sidecar_text), "IMG_0001.JPG").unwrap();
    assert_eq!(
        reloaded.export_metadata(),
        ExportMetadata::Strip,
        "mark read back by a fresh process"
    );
    assert_eq!(
        reloaded.get(OpKind::Exposure),
        Some(Op::Exposure(0.5)),
        "the edit is intact too"
    );
}

#[test]
fn marking_does_not_disturb_edit_undo_redo_exif_xmp_iptc_or_legacy_keys() {
    // A rich sidecar: the legacy app keys, a future fotella key, and fotella's own
    // edit, undo and redo sections produced by a real edit-then-undo.
    let mut ini = LosslessIni::parse(SIDECAR);
    let mut stack = EditStack::new();
    stack.set(Op::Exposure(0.75)).unwrap();
    stack.set(Op::Contrast(1.2)).unwrap();
    stack.undo().unwrap(); // contrast now on the redo stack
    write_stack(&mut ini, "IMG_0001.JPG", &stack);
    let before = ini.to_string_lossless();
    assert!(
        before.contains("[fotella.undo:IMG_0001.JPG]"),
        "undo section present"
    );
    assert!(
        before.contains("[fotella.redo:IMG_0001.JPG]"),
        "redo section present"
    );

    // Now add a strip mark and rewrite. Nothing else should move.
    stack.set_export_metadata(ExportMetadata::Strip);
    write_stack(&mut ini, "IMG_0001.JPG", &stack);
    let after = ini.to_string_lossless();

    // The only difference is the new export_metadata line inside the edit
    // section. Everything else is byte-identical.
    assert!(after.contains("export_metadata=strip\r\n"));
    let after_without_mark = after.replace("export_metadata=strip\r\n", "");
    assert_eq!(
        after_without_mark, before,
        "the mark is the only change:\n{after}"
    );

    // the legacy app keys (standing in for EXIF/XMP/IPTC in the sidecar) are intact.
    assert!(after.contains("star=yes\r\n"));
    assert!(after.contains("caption=Alfama rooftops\r\n"));
    assert!(
        after.contains("rotate=rotate(1)\r\n"),
        "the legacy app's own rotate key untouched"
    );
    assert!(after.contains("fotella_future_key=keep_me\r\n"));

    // The edit, undo and redo state all read back unchanged alongside the mark.
    let back = read_stack(&LosslessIni::parse(&after), "IMG_0001.JPG").unwrap();
    assert_eq!(back.get(OpKind::Exposure), Some(Op::Exposure(0.75)));
    assert_eq!(back.get(OpKind::Contrast), None, "contrast is still undone");
    assert_eq!(back.journal().len(), 1, "undo journal unchanged");
    assert_eq!(back.redo_stack().len(), 1, "redo stack unchanged");
    assert_eq!(back.export_metadata(), ExportMetadata::Strip);
}

#[test]
fn an_unmarked_mark_on_an_edited_photo_does_not_add_the_key() {
    // A photo with a real edit but no strip mark: the edit section exists but
    // carries no export_metadata key, so carry stays implicit.
    let mut ini = LosslessIni::parse(SIDECAR);
    let mut stack = EditStack::new();
    stack.set(Op::Exposure(0.5)).unwrap();
    write_stack(&mut ini, "IMG_0001.JPG", &stack);
    let out = ini.to_string_lossless();
    assert!(
        out.contains("[fotella.edit:IMG_0001.JPG]\r\n"),
        "edit header present for the op"
    );
    assert!(out.contains("exposure=0.5\r\n"));
    assert!(
        !out.contains("export_metadata"),
        "no mark means no key even with an edit present"
    );
}

#[test]
fn a_non_strip_value_reads_as_carry_and_never_strips() {
    // Inference-guarded behaviour: a hand-edited or future value other than
    // `strip` must read as carry, so a lost or garbled mark can never silently
    // strip metadata the user did not ask to drop.
    let sidecar = "\
[fotella.edit:IMG_0001.JPG]\r\n\
exposure=0.5\r\n\
export_metadata=keep\r\n";
    let back = read_stack(&LosslessIni::parse(sidecar), "IMG_0001.JPG").unwrap();
    assert_eq!(
        back.export_metadata(),
        ExportMetadata::Carry,
        "a non-strip value is carry"
    );
    assert_eq!(
        back.get(OpKind::Exposure),
        Some(Op::Exposure(0.5)),
        "the edit still parses"
    );
}

/// A sidecar written before the rename to Fotella must still load, and a
/// save must migrate it: the data moves under the new section prefix and the old
/// section is retired, so the file never carries the edit history twice.
#[test]
fn a_pre_rename_sidecar_loads_and_is_migrated_on_save() {
    let mut ini = LosslessIni::parse(
        "[IMG_0001.JPG]\r\nstar=yes\r\n[grainfold.edit:IMG_0001.JPG]\r\nexposure=0.5\r\n",
    );
    let stack = read_stack(&ini, "IMG_0001.JPG").unwrap();
    assert_eq!(
        stack.get(OpKind::Exposure),
        Some(Op::Exposure(0.5)),
        "the edit written before the rename is still loaded"
    );

    write_stack(&mut ini, "IMG_0001.JPG", &stack);
    let out = ini.to_string_lossless();
    assert!(
        out.contains("[fotella.edit:IMG_0001.JPG]"),
        "the save writes the current prefix"
    );
    assert!(
        !out.contains("[grainfold.edit:IMG_0001.JPG]"),
        "the pre-rename section is retired, not duplicated"
    );
    assert!(
        out.contains("star=yes"),
        "the legacy app's own keys are untouched"
    );
}

/// The undo journal and redo stack written before the rename must load and
/// migrate the same way the edit section does: both still work after a load,
/// and a save moves them under the current prefixes and retires the old ones.
#[test]
fn pre_rename_undo_and_redo_sections_load_and_are_migrated_on_save() {
    // One edit kept, one undone: the journal and the redo stack each hold one
    // entry. Written by the current writer, then respelled with the pre-rename
    // prefix so the entry bodies are exactly what a save produces.
    let mut stack = EditStack::new();
    stack.set(Op::Exposure(0.5)).unwrap();
    stack.set(Op::Contrast(1.2)).unwrap();
    stack.undo().unwrap();
    let mut current = LosslessIni::parse("[IMG_0001.JPG]\r\nstar=yes\r\n");
    write_stack(&mut current, "IMG_0001.JPG", &stack);
    let legacy = current
        .to_string_lossless()
        .replace("[fotella.", "[grainfold.");
    assert!(
        legacy.contains("[grainfold.undo:IMG_0001.JPG]")
            && legacy.contains("[grainfold.redo:IMG_0001.JPG]")
            && !legacy.contains("[fotella."),
        "the input carries only the pre-rename undo and redo sections"
    );

    let mut ini = LosslessIni::parse(&legacy);
    let mut loaded = read_stack(&ini, "IMG_0001.JPG").unwrap();
    assert_eq!(loaded.journal().len(), 1, "the pre-rename undo entry loads");
    assert_eq!(
        loaded.redo_stack().len(),
        1,
        "the pre-rename redo entry loads"
    );

    write_stack(&mut ini, "IMG_0001.JPG", &loaded);
    let out = ini.to_string_lossless();
    assert!(
        out.contains("[fotella.undo:IMG_0001.JPG]"),
        "the save writes the current undo prefix"
    );
    assert!(
        out.contains("[fotella.redo:IMG_0001.JPG]"),
        "the save writes the current redo prefix"
    );
    assert!(
        !out.contains("[grainfold.undo:IMG_0001.JPG]"),
        "the pre-rename undo section is retired, not duplicated"
    );
    assert!(
        !out.contains("[grainfold.redo:IMG_0001.JPG]"),
        "the pre-rename redo section is retired, not duplicated"
    );
    assert!(
        out.contains("star=yes"),
        "the legacy app's own keys are untouched"
    );

    // The migrated history still drives undo and redo after a reload.
    let mut reloaded = read_stack(&LosslessIni::parse(&out), "IMG_0001.JPG").unwrap();
    reloaded.redo().unwrap();
    assert_eq!(
        reloaded.get(OpKind::Contrast),
        Some(Op::Contrast(1.2)),
        "the migrated redo entry restores the undone edit"
    );
    loaded.undo().unwrap();
    assert_eq!(
        loaded.get(OpKind::Exposure),
        None,
        "the loaded undo entry reverts the kept edit"
    );
}
