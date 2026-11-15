//! Round-11 tuning and effect integration tests.

use fotella_catalog::LosslessIni;
use fotella_edit::{
    apply, apply_band, neutral_balance_from_sample, read_stack, write_stack, Band, EditError,
    EditStack, FilmGrain, FilteredBw, FocalBw, Glow, GraduatedTint, NeutralBalance, Op, OpKind,
    SoftFocus, Tint,
};

fn pixels(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            out.extend_from_slice(&[
                (20 + x * 70) as u8,
                (30 + y * 70) as u8,
                (40 + (x + y) * 30) as u8,
                180 + ((x + y) % 2) as u8,
            ]);
        }
    }
    out
}

fn operations() -> [Op; 12] {
    [
        Op::FillLight(0.55),
        Op::Highlights(0.6),
        Op::Shadows(0.6),
        Op::ColorTemperature(0.5),
        Op::NeutralBalance(neutral_balance_from_sample([180, 160, 140])),
        Op::Sharpen(1.0),
        Op::FilteredBw(FilteredBw::new([220, 50, 40], 0.9).unwrap()),
        Op::FocalBw(FocalBw::new(0.9, 0.3, 0.5, 0.5, 0.5).unwrap()),
        Op::GraduatedTint(GraduatedTint::new([123, 180, 216], 0.9, 0.5, 0.6, 0.5).unwrap()),
        Op::Sepia(0.8),
        Op::Tint(Tint::new([40, 120, 220], 0.8).unwrap()),
        Op::FilmGrain(FilmGrain::new(0.5, 0x1234_5678).unwrap()),
    ]
}

fn neutral_operations() -> [Op; 14] {
    [
        Op::FillLight(0.0),
        Op::Highlights(0.0),
        Op::Shadows(0.0),
        Op::ColorTemperature(0.0),
        Op::NeutralBalance(NeutralBalance::IDENTITY),
        Op::Sharpen(0.0),
        Op::FilteredBw(FilteredBw::identity([220, 50, 40])),
        Op::FocalBw(FocalBw::identity(0.3, 0.5, 0.5, 0.5)),
        Op::GraduatedTint(GraduatedTint::identity([123, 180, 216], 0.5, 0.6, 0.5)),
        Op::Sepia(0.0),
        Op::Tint(Tint::identity([40, 120, 220])),
        Op::SoftFocus(SoftFocus::identity(0.3, 0.5, 0.5, 0.5)),
        Op::Glow(Glow::identity(0.35)),
        Op::FilmGrain(FilmGrain::identity(0x1234_5678)),
    ]
}

#[test]
fn round11_parameters_are_bounded_and_serialise_losslessly() {
    assert!(Op::FillLight(-0.01).validate().is_err());
    assert!(Op::Highlights(1.01).validate().is_err());
    assert!(Op::Shadows(-1.01).validate().is_err());
    assert!(Op::ColorTemperature(f32::NAN).validate().is_err());
    assert!(Op::Sharpen(2.01).validate().is_err());
    assert!(Op::Sepia(1.01).validate().is_err());
    assert!(Tint::new([1, 2, 3], -0.01).is_err());
    assert!(FilmGrain::new(1.01, 5).is_err());
    assert!(Op::NeutralBalance(NeutralBalance {
        l: 0.24,
        m: 1.0,
        s: 1.0,
    })
    .validate()
    .is_err());

    for op in operations() {
        let text = op.serialize_value();
        assert_eq!(
            Op::parse(op.kind(), &text).unwrap(),
            op,
            "{op:?} via {text}"
        );
    }
}

#[test]
fn every_round11_neutral_is_a_byte_exact_pixel_no_op() {
    let (width, height) = (4, 4);
    let source = pixels(width, height);
    for op in neutral_operations() {
        let mut stack = EditStack::new();
        stack.set(op.clone()).unwrap();
        let (out_w, out_h, output) = apply(&stack, width, height, &source, 0);
        assert_eq!((out_w, out_h), (width, height), "{op:?}");
        assert_eq!(output, source, "neutral {op:?} drifted pixels");
    }
}

#[test]
fn every_round11_operation_changes_known_pixels_and_survives_reload_and_undo() {
    let (width, height) = (4, 4);
    let source = pixels(width, height);
    for op in operations() {
        let mut stack = EditStack::new();
        stack.set(op.clone()).unwrap();
        let (_, _, edited) = apply(&stack, width, height, &source, 0);
        assert_ne!(edited, source, "{op:?} did not change the fixture pixels");

        let mut ini = LosslessIni::parse("[encoding]\r\nutf8=1\r\n");
        write_stack(&mut ini, "round11.jpg", &stack);
        let bytes = ini.to_string_lossless();
        assert!(!bytes.replace("\r\n", "").contains('\n'));
        drop(stack);

        let reparsed = LosslessIni::parse(&bytes);
        let mut reloaded = read_stack(&reparsed, "round11.jpg").unwrap();
        assert_eq!(
            reloaded.get(op.kind()),
            Some(op.clone()),
            "reload of {op:?}"
        );
        let (_, _, after_reload) = apply(&reloaded, width, height, &source, 0);
        assert_eq!(after_reload, edited, "pixel result after reload of {op:?}");

        reloaded.undo().unwrap();
        let (_, _, after_undo) = apply(&reloaded, width, height, &source, 0);
        assert_eq!(after_undo, source, "pixel undo of {op:?}");

        let mut after_undo_ini = LosslessIni::parse(&bytes);
        write_stack(&mut after_undo_ini, "round11.jpg", &reloaded);
        let redo_bytes = after_undo_ini.to_string_lossless();
        drop(reloaded);
        let reparsed_undo = LosslessIni::parse(&redo_bytes);
        let mut redo_reloaded = read_stack(&reparsed_undo, "round11.jpg").unwrap();
        redo_reloaded.redo().unwrap();
        let (_, _, after_redo) = apply(&redo_reloaded, width, height, &source, 0);
        assert_eq!(after_redo, edited, "pixel redo after reload of {op:?}");
    }
}

#[test]
fn undoing_b_leaves_exactly_the_pixels_from_a() {
    let (width, height) = (4, 4);
    let source = pixels(width, height);

    let mut a_only = EditStack::new();
    a_only.set(Op::FillLight(0.6)).unwrap();
    let (_, _, expected) = apply(&a_only, width, height, &source, 0);

    let mut combined = EditStack::new();
    combined.set(Op::FillLight(0.6)).unwrap();
    combined.set(Op::Sepia(0.75)).unwrap();
    let (_, _, with_b) = apply(&combined, width, height, &source, 0);
    assert_ne!(with_b, expected);

    assert_eq!(combined.undo().unwrap().unwrap().kinds(), [OpKind::Sepia]);
    let (_, _, after_undo) = apply(&combined, width, height, &source, 0);
    assert_eq!(after_undo, expected);
}

#[test]
fn filtered_bw_rejects_out_of_bounds_at_construction_and_parse() {
    for (value, text) in [(f32::NAN, "NaN"), (-0.01, "-0.01"), (1.01, "1.01")] {
        assert!(
            matches!(
                FilteredBw::new([220, 50, 40], value),
                Err(EditError::OutOfBounds { .. })
            ),
            "construct {text}"
        );
        let parsed = Op::parse(OpKind::FilteredBw, &format!("filteredbw(220,50,40,{text})"));
        assert!(
            matches!(parsed, Err(EditError::OutOfBounds { .. })),
            "parse {text}: {parsed:?}"
        );
    }
    // A stored value can never be clamped into range: the validate path refuses
    // it too, whichever way the op was built.
    let ok = Op::FilteredBw(FilteredBw::new([220, 50, 40], 1.0).unwrap());
    assert_eq!(ok.validate().unwrap(), ok);
    assert!(matches!(
        Op::parse(OpKind::FilteredBw, "filteredbw(220,50,40)"),
        Err(EditError::Parse(_))
    ));
    assert!(matches!(
        Op::parse(OpKind::FilteredBw, "filteredbw(300,50,40,0.5)"),
        Err(EditError::Parse(_))
    ));

    let op = Op::FilteredBw(FilteredBw::new([220, 50, 40], 0.35).unwrap());
    assert_eq!(
        op.serialize_value(),
        "filteredbw(220,50,40,0.35);color_model=linear-rec709"
    );
    assert_eq!(
        Op::parse(OpKind::FilteredBw, &op.serialize_value()).unwrap(),
        op
    );
    assert_eq!(OpKind::from_key("filteredbw"), Some(OpKind::FilteredBw));
}

#[test]
fn focal_bw_rejects_out_of_bounds_at_construction_and_parse() {
    let base = [0.5f32, 0.3, 0.5, 0.5, 0.5];
    for (value, text) in [(f32::NAN, "NaN"), (-0.01, "-0.01"), (1.01, "1.01")] {
        for slot in 0..5 {
            let mut p = base;
            p[slot] = value;
            assert!(
                matches!(
                    FocalBw::new(p[0], p[1], p[2], p[3], p[4]),
                    Err(EditError::OutOfBounds { .. })
                ),
                "construct {text} in slot {slot}"
            );
            let mut parts = base.map(|v| v.to_string());
            parts[slot] = text.to_string();
            let parsed = Op::parse(OpKind::FocalBw, &format!("focalbw({})", parts.join(",")));
            assert!(
                matches!(parsed, Err(EditError::OutOfBounds { .. })),
                "parse {text} in slot {slot}: {parsed:?}"
            );
        }
    }
    assert!(matches!(
        Op::parse(OpKind::FocalBw, "focalbw(0.5,0.3,0.5,0.5)"),
        Err(EditError::Parse(_))
    ));
    assert!(matches!(
        Op::parse(OpKind::FocalBw, "focalbw(0.5,0.3,0.5,0.5,0.5,0.5)"),
        Err(EditError::Parse(_))
    ));

    let op = Op::FocalBw(FocalBw::new(0.35, 0.3, 0.5, 0.25, 0.75).unwrap());
    assert_eq!(
        op.serialize_value(),
        "focalbw(0.35,0.3,0.5,0.25,0.75);color_model=linear-rec709"
    );
    assert_eq!(
        Op::parse(OpKind::FocalBw, &op.serialize_value()).unwrap(),
        op
    );
    assert_eq!(OpKind::from_key("focalbw"), Some(OpKind::FocalBw));
}

#[test]
fn soft_focus_rejects_out_of_bounds_at_construction_and_parse() {
    let base = [0.5f32, 0.3, 0.5, 0.5, 0.5];
    for (value, text) in [(f32::NAN, "NaN"), (-0.01, "-0.01"), (1.01, "1.01")] {
        for slot in 0..5 {
            let mut p = base;
            p[slot] = value;
            assert!(
                matches!(
                    SoftFocus::new(p[0], p[1], p[2], p[3], p[4]),
                    Err(EditError::OutOfBounds { .. })
                ),
                "construct {text} in slot {slot}"
            );
            let mut parts = base.map(|v| v.to_string());
            parts[slot] = text.to_string();
            let parsed = Op::parse(
                OpKind::SoftFocus,
                &format!("softfocus({})", parts.join(",")),
            );
            assert!(
                matches!(parsed, Err(EditError::OutOfBounds { .. })),
                "parse {text} in slot {slot}: {parsed:?}"
            );
        }
    }
    assert!(matches!(
        Op::parse(OpKind::SoftFocus, "softfocus(0.5,0.3,0.5,0.5)"),
        Err(EditError::Parse(_))
    ));
    assert!(matches!(
        Op::parse(OpKind::SoftFocus, "softfocus(0.5,0.3,0.5,0.5,0.5,0.5)"),
        Err(EditError::Parse(_))
    ));

    let op = Op::SoftFocus(SoftFocus::new(0.35, 0.3, 0.5, 0.25, 0.75).unwrap());
    assert_eq!(
        op.serialize_value(),
        "softfocus(0.35,0.3,0.5,0.25,0.75);color_model=linear-rec709"
    );
    assert_eq!(
        Op::parse(OpKind::SoftFocus, &op.serialize_value()).unwrap(),
        op
    );
    assert_eq!(OpKind::from_key("softfocus"), Some(OpKind::SoftFocus));
}

#[test]
fn glow_rejects_out_of_bounds_at_construction_and_parse() {
    let base = [0.5f32, 0.35];
    for (value, text) in [(f32::NAN, "NaN"), (-0.01, "-0.01"), (1.01, "1.01")] {
        for slot in 0..2 {
            let mut p = base;
            p[slot] = value;
            assert!(
                matches!(Glow::new(p[0], p[1]), Err(EditError::OutOfBounds { .. })),
                "construct {text} in slot {slot}"
            );
            let mut parts = base.map(|v| v.to_string());
            parts[slot] = text.to_string();
            let parsed = Op::parse(OpKind::Glow, &format!("glow({})", parts.join(",")));
            assert!(
                matches!(parsed, Err(EditError::OutOfBounds { .. })),
                "parse {text} in slot {slot}: {parsed:?}"
            );
        }
    }
    assert!(matches!(
        Op::parse(OpKind::Glow, "glow(0.5)"),
        Err(EditError::Parse(_))
    ));
    assert!(matches!(
        Op::parse(OpKind::Glow, "glow(0.5,0.3,0.5)"),
        Err(EditError::Parse(_))
    ));

    let op = Op::Glow(Glow::new(0.35, 0.6).unwrap());
    assert_eq!(
        op.serialize_value(),
        "glow(0.35,0.6);color_model=linear-rec709"
    );
    assert_eq!(Op::parse(OpKind::Glow, &op.serialize_value()).unwrap(), op);
    assert_eq!(OpKind::from_key("glow"), Some(OpKind::Glow));
}

#[test]
fn blur_ops_sit_between_tint_and_grain_and_render_deterministically() {
    // 25 since Retouch joined between red eye and levels, 30 with tabs 4 and 5, 35
    // with the five frames.
    assert_eq!(OpKind::ALL.len(), 51);
    let pos = |k| OpKind::ALL.iter().position(|x| *x == k).unwrap();
    assert_eq!(pos(OpKind::SoftFocus), pos(OpKind::Tint) + 1);
    assert_eq!(pos(OpKind::Glow), pos(OpKind::SoftFocus) + 1);
    assert_eq!(pos(OpKind::FilmGrain), pos(OpKind::Glow) + 1);

    let (width, height) = (16, 12);
    let source = pixels(width, height);
    for op in [
        Op::SoftFocus(SoftFocus::new(0.8, 0.3, 0.5, 0.5, 0.5).unwrap()),
        Op::Glow(Glow::new(0.8, 0.35).unwrap()),
    ] {
        let mut stack = EditStack::new();
        stack.set(op.clone()).unwrap();
        let first = apply(&stack, width, height, &source, 7);
        let second = apply(&stack, width, height, &source, 7);
        assert_eq!(first, second, "{op:?} is not deterministic");
    }
}

#[test]
fn graduated_tint_rejects_out_of_bounds_at_construction_and_parse() {
    let base = [0.5f32, 0.5, 0.6, 0.5];
    let c = [123, 180, 216];
    for (value, text) in [(f32::NAN, "NaN"), (-0.01, "-0.01"), (1.01, "1.01")] {
        for slot in 0..4 {
            let mut p = base;
            p[slot] = value;
            assert!(
                matches!(
                    GraduatedTint::new(c, p[0], p[1], p[2], p[3]),
                    Err(EditError::OutOfBounds { .. })
                ),
                "construct {text} in slot {slot}"
            );
            let mut parts = base.map(|v| v.to_string());
            parts[slot] = text.to_string();
            let parsed = Op::parse(
                OpKind::GraduatedTint,
                &format!("graduatedtint(123,180,216,{})", parts.join(",")),
            );
            assert!(
                matches!(parsed, Err(EditError::OutOfBounds { .. })),
                "parse {text} in slot {slot}: {parsed:?}"
            );
        }
    }
    for bad in [
        "graduatedtint(123,180,216,0.5,0.5,0.6)",
        "graduatedtint(123,180,216,0.5,0.5,0.6,0.5,0.5)",
        "graduatedtint(256,180,216,0.5,0.5,0.6,0.5)",
        "graduatedtint(-1,180,216,0.5,0.5,0.6,0.5)",
        "graduatedtint(123,180,1.5,0.5,0.5,0.6,0.5)",
    ] {
        assert!(
            matches!(
                Op::parse(OpKind::GraduatedTint, bad),
                Err(EditError::Parse(_))
            ),
            "{bad}"
        );
    }

    let op = Op::GraduatedTint(GraduatedTint::new(c, 0.35, 0.5, 0.6, 0.25).unwrap());
    assert_eq!(
        op.serialize_value(),
        "graduatedtint(123,180,216,0.35,0.5,0.6,0.25);color_model=linear-rec709"
    );
    assert_eq!(
        Op::parse(OpKind::GraduatedTint, &op.serialize_value()).unwrap(),
        op
    );
    assert_eq!(
        OpKind::from_key("graduatedtint"),
        Some(OpKind::GraduatedTint)
    );
    assert!(GraduatedTint::DEFAULT.with_amount(0.0).is_ok());
}

#[test]
fn graduated_tint_apply_band_over_row_chunks_equals_apply() {
    let (width, height) = (32u32, 32u32);
    let source = pixels(width, height);
    let mut stack = EditStack::new();
    stack
        .set(Op::GraduatedTint(
            GraduatedTint::new([123, 180, 216], 0.9, 0.5, 1.0, 0.5).unwrap(),
        ))
        .unwrap();
    let (_, _, expected) = apply(&stack, width, height, &source, 3);
    assert_ne!(expected, source);

    let row_len = (width * 4) as usize;
    for chunk_rows in [3u32, 5, 8] {
        let mut banded = source.clone();
        for (i, chunk) in banded.chunks_mut(chunk_rows as usize * row_len).enumerate() {
            let rows = (chunk.len() / row_len) as u32;
            let band = Band {
                top: i as u32 * chunk_rows,
                full_height: height,
            };
            apply_band(&stack, width, rows, chunk, 3, band);
        }
        assert_eq!(banded, expected, "chunks of {chunk_rows} rows");
    }
}

#[test]
fn apply_band_over_row_chunks_equals_apply() {
    let (width, height) = (9u32, 11u32);
    let source = pixels(width, height);
    let mut stack = EditStack::new();
    stack
        .set(Op::FocalBw(
            FocalBw::new(0.8, 0.25, 0.6, 0.4, 0.55).unwrap(),
        ))
        .unwrap();
    stack.set(Op::Sepia(0.5)).unwrap();
    let (_, _, expected) = apply(&stack, width, height, &source, 3);
    assert_ne!(expected, source);

    let row_len = (width * 4) as usize;
    for chunk_rows in [1u32, 2, 3, 4] {
        let mut banded = source.clone();
        for (i, chunk) in banded.chunks_mut(chunk_rows as usize * row_len).enumerate() {
            let rows = (chunk.len() / row_len) as u32;
            let band = Band {
                top: i as u32 * chunk_rows,
                full_height: height,
            };
            apply_band(&stack, width, rows, chunk, 3, band);
        }
        assert_eq!(banded, expected, "chunks of {chunk_rows} rows");
    }
}

const LINEAR_OPS: [(OpKind, &str); 8] = [
    (OpKind::FilteredBw, "filteredbw(220,50,40,0.35)"),
    (OpKind::FocalBw, "focalbw(0.35,0.3,0.5,0.25,0.75)"),
    (OpKind::SoftFocus, "softfocus(0.35,0.3,0.5,0.25,0.75)"),
    (OpKind::Glow, "glow(0.35,0.6)"),
    (
        OpKind::GraduatedTint,
        "graduatedtint(123,180,216,0.35,0.5,0.6,0.25)",
    ),
    (OpKind::RedEye, "redeye(1;0.25,0.25,0.5,0.5)"),
    (OpKind::Levels, "levels(0.1,0.9)"),
    (OpKind::NeutralBalance, "balance(1.2,1,0.9)"),
];

#[test]
fn linear_ops_record_their_colour_model_through_the_ini_text_and_undo_journal() {
    let mut stack = EditStack::new();
    for (kind, text) in LINEAR_OPS {
        stack.set(Op::parse(kind, text).unwrap()).unwrap();
    }
    // A scalar op carries no marker.
    stack.set(Op::Exposure(0.5)).unwrap();

    let mut ini = LosslessIni::parse("[encoding]\r\nutf8=1\r\n");
    write_stack(&mut ini, "m.jpg", &stack);
    let text = ini.to_string_lossless();
    assert_eq!(text.matches("color_model=linear-rec709").count(), 8 + 8);
    assert!(text.contains("filteredbw=filteredbw(220,50,40,0.35);color_model=linear-rec709"));
    assert!(text.contains("redeye=redeye(1;0.25,0.25,0.5,0.5);color_model=linear-rec709"));
    assert!(text.contains("exposure=0.5\r\n"));

    let mut back = read_stack(&LosslessIni::parse(&text), "m.jpg").unwrap();
    assert_eq!(back, stack);

    // Undo still works from the reloaded journal: exposure was the last edit.
    back.undo().unwrap();
    assert_eq!(back.get(OpKind::Exposure), None);
    assert!(back.get(OpKind::FilteredBw).is_some());
}

#[test]
fn pre_marker_sidecars_load_to_the_same_ops_as_marked_ones() {
    for (kind, text) in LINEAR_OPS {
        let plain = Op::parse(kind, text).unwrap();
        let marked = Op::parse(kind, &format!("{text};color_model=linear-rec709")).unwrap();
        let spaced = Op::parse(kind, &format!("{text} ; color_model = linear-rec709 ")).unwrap();
        assert_eq!(plain, marked);
        assert_eq!(plain, spaced);
        assert_eq!(plain.color_model(), Some("linear-rec709"));
    }

    let section = "[encoding]\r\nutf8=1\r\n[fotella.edit:p.jpg]\r\n\
        filteredbw=filteredbw(220,50,40,0.35)\r\n\
        redeye=redeye(1;0.25,0.25,0.5,0.5)\r\n";
    let old = read_stack(&LosslessIni::parse(section), "p.jpg").unwrap();
    let mut expected = EditStack::new();
    expected
        .set(Op::parse(OpKind::FilteredBw, "filteredbw(220,50,40,0.35)").unwrap())
        .unwrap();
    expected
        .set(Op::parse(OpKind::RedEye, "redeye(1;0.25,0.25,0.5,0.5)").unwrap())
        .unwrap();
    assert_eq!(
        old.get(OpKind::FilteredBw),
        expected.get(OpKind::FilteredBw)
    );
    assert_eq!(old.get(OpKind::RedEye), expected.get(OpKind::RedEye));
}

#[test]
fn unknown_colour_models_and_misplaced_markers_are_parse_errors() {
    for (kind, text) in [
        (
            OpKind::FilteredBw,
            "filteredbw(220,50,40,0.35);color_model=gamma-rec601",
        ),
        (
            OpKind::FilteredBw,
            "filteredbw(220,50,40,0.35);color_model=",
        ),
        (
            OpKind::FilteredBw,
            "filteredbw(220,50,40,0.35);colour=linear-rec709",
        ),
        (
            OpKind::RedEye,
            "redeye(1;0.25,0.25,0.5,0.5);color_model=srgb",
        ),
        (
            OpKind::Tint,
            "tint(123,180,216,0.5);color_model=linear-rec709",
        ),
        (OpKind::FilmGrain, "grain(0.5,7);color_model=linear-rec709"),
    ] {
        assert!(
            matches!(Op::parse(kind, text), Err(EditError::Parse(_))),
            "{text:?}"
        );
    }
    assert_eq!(Op::Exposure(0.5).color_model(), None);
}
