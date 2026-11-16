//! Cross-effect invariants for the Picasa tab 4 and tab 5 effects.

#[path = "support/picasa_parity.rs"]
mod picasa_parity;

use fotella_edit::{Frame, Op, OpKind, RenderVersion, Vignette};
use picasa_parity::{load_fixture, mad, render_fixture};

fn effects() -> [Op; 24] {
    [
        Op::Invert(1.0),
        Op::Posterize(8),
        Op::Pixelate(0.02),
        Op::Vignette(Vignette::DEFAULT),
        Op::Border(Frame::BORDER),
        Op::Polaroid(Frame::POLAROID),
        Op::DropShadow(Frame::DROP_SHADOW),
        Op::MuseumMatte(Frame::MUSEUM_MATTE),
        Op::Cinemascope(1.0),
        Op::Infrared(1.0),
        Op::HeatMap(1.0),
        Op::DuoTone(1.0),
        Op::PencilSketch(1.0),
        Op::Neon(1.0),
        Op::ComicBook(1.0),
        Op::Lomo(1.0),
        Op::Holga(1.0),
        Op::Hdr(1.0),
        Op::Orton(1.0),
        Op::Sixties(1.0),
        Op::CrossProcess(1.0),
        Op::Boost(1.0),
        Op::Soften(1.0),
        Op::FocalZoom(1.0),
    ]
}

fn frame_effect_can_replace_alpha(kind: OpKind) -> bool {
    matches!(
        kind,
        OpKind::Border
            | OpKind::Polaroid
            | OpKind::DropShadow
            | OpKind::MuseumMatte
            | OpKind::Cinemascope
    )
}

#[test]
fn default_effects_keep_fixture_shape_are_deterministic_and_nontrivial() {
    let src = load_fixture();
    let no_edit = render_fixture(RenderVersion::V4, &[]);

    for op in effects() {
        let key = op.kind().key();
        let first = render_fixture(RenderVersion::V4, std::slice::from_ref(&op));
        let second = render_fixture(RenderVersion::V4, std::slice::from_ref(&op));

        assert_eq!(first.len(), src.len(), "{key}: byte length changed");
        assert_eq!(first, second, "{key}: repeated renders differ");
        let difference = mad(&no_edit, &first);
        assert!(
            difference > 0.5,
            "{key}: mean absolute difference from no edit is {difference}"
        );
    }
}

#[test]
fn default_non_frame_effects_preserve_fixture_alpha() {
    let src = load_fixture();

    for op in effects() {
        let kind = op.kind();
        if frame_effect_can_replace_alpha(kind) {
            continue;
        }
        let out = render_fixture(RenderVersion::V4, std::slice::from_ref(&op));
        for (pixel, (input, output)) in src
            .as_chunks::<4>()
            .0
            .iter()
            .zip(out.as_chunks::<4>().0)
            .enumerate()
        {
            assert_eq!(
                output[3],
                input[3],
                "{}: alpha at pixel {pixel}",
                kind.key()
            );
        }
    }
}

#[test]
fn default_effect_table_matches_the_op_kind_all_tab45_block() {
    let first = OpKind::ALL
        .iter()
        .position(|kind| *kind == OpKind::Invert)
        .expect("Invert is in OpKind::ALL");
    let after_last = OpKind::ALL
        .iter()
        .position(|kind| *kind == OpKind::Text)
        .expect("Text follows the tab 4 and tab 5 effects in OpKind::ALL");
    let expected = &OpKind::ALL[first..after_last];
    let effects = effects();

    assert_eq!(effects.len(), expected.len(), "effect table row count");
    for (op, expected_kind) in effects.iter().zip(expected) {
        assert_eq!(op.kind(), *expected_kind, "effect table order");
    }
}
