//! Round-11 tuning and effect integration tests.

use fotella_catalog::PicasaIni;
use fotella_edit::{
    apply, neutral_balance_from_sample, read_stack, write_stack, EditStack, FilmGrain,
    NeutralBalance, Op, OpKind, Tint,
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

fn operations() -> [Op; 9] {
    [
        Op::FillLight(0.55),
        Op::Highlights(0.6),
        Op::Shadows(0.6),
        Op::ColorTemperature(0.5),
        Op::NeutralBalance(neutral_balance_from_sample([180, 160, 140])),
        Op::Sharpen(1.0),
        Op::Sepia(0.8),
        Op::Tint(Tint::new([40, 120, 220], 0.8).unwrap()),
        Op::FilmGrain(FilmGrain::new(0.5, 0x1234_5678).unwrap()),
    ]
}

fn neutral_operations() -> [Op; 9] {
    [
        Op::FillLight(0.0),
        Op::Highlights(0.0),
        Op::Shadows(0.0),
        Op::ColorTemperature(0.0),
        Op::NeutralBalance(NeutralBalance::IDENTITY),
        Op::Sharpen(0.0),
        Op::Sepia(0.0),
        Op::Tint(Tint::identity([40, 120, 220])),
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
        stack.set(op).unwrap();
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
        stack.set(op).unwrap();
        let (_, _, edited) = apply(&stack, width, height, &source, 0);
        assert_ne!(edited, source, "{op:?} did not change the fixture pixels");

        let mut ini = PicasaIni::parse("[encoding]\r\nutf8=1\r\n");
        write_stack(&mut ini, "round11.jpg", &stack);
        let bytes = ini.to_string_lossless();
        assert!(!bytes.replace("\r\n", "").contains('\n'));
        drop(stack);

        let reparsed = PicasaIni::parse(&bytes);
        let mut reloaded = read_stack(&reparsed, "round11.jpg").unwrap();
        assert_eq!(reloaded.get(op.kind()), Some(op), "reload of {op:?}");
        let (_, _, after_reload) = apply(&reloaded, width, height, &source, 0);
        assert_eq!(after_reload, edited, "pixel result after reload of {op:?}");

        reloaded.undo().unwrap();
        let (_, _, after_undo) = apply(&reloaded, width, height, &source, 0);
        assert_eq!(after_undo, source, "pixel undo of {op:?}");

        let mut after_undo_ini = PicasaIni::parse(&bytes);
        write_stack(&mut after_undo_ini, "round11.jpg", &reloaded);
        let redo_bytes = after_undo_ini.to_string_lossless();
        drop(reloaded);
        let reparsed_undo = PicasaIni::parse(&redo_bytes);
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

    assert_eq!(combined.undo().unwrap().unwrap().op.kind(), OpKind::Sepia);
    let (_, _, after_undo) = apply(&combined, width, height, &source, 0);
    assert_eq!(after_undo, expected);
}
