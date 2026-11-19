//! The Text op: Fotella's own sidecar record, the one-way read of the legacy app's
//! legacy record, font fallback, and where text sits in the render.

use fotella_catalog::LosslessIni;
use fotella_edit::{
    apply, apply_band, read_stack, resolve_family, write_stack, Band, EditStack, FilmGrain, Op,
    OpKind, TextAlign, TextBox,
};

/// The record the legacy app 3.9 wrote for case 5 of the 2026-10-20 capture.
const CASE_5: &str = "1;139;12;Hello Legacy;Andale Mono;0.151423,0.270512,0.055556,5.733205;v1,4284678174,4278190080,128.000000,1.000000,0.000000,0.468750,700,0,49152;;";

/// The record the legacy app 3.9 wrote for case 6: 96 pt, running off the frame.
const CASE_6: &str = "1;177;49;OVERFLOW TEST THIS STRING RUNS OFF THE FRAME EDGE;Andale Mono;-1.532812,0.721979,0.266667,0.000000;v1,4284678174,4278190080,128.000000,1.000000,0.000000,0.468750,700,0,49152;;";

const NO_SUCH_FAMILY: &str = "Fotella No Such Family 7f3a";

fn sample_box() -> TextBox {
    TextBox::new("Hi, Mum :) 100% (ok);\nline two é", "Andale Mono")
        .and_then(|b| b.with_position(0.25, 0.75))
        .and_then(|b| b.with_size(36.0))
        .and_then(|b| b.with_rotation(0.5))
        .and_then(|b| b.with_fill(0xFF63_001E))
        .and_then(|b| b.with_outline(0x8000_0000))
        .and_then(|b| b.with_outline_width(0.1))
        .and_then(|b| b.with_weight(700))
        .and_then(|b| b.with_align(TextAlign::Right))
        .unwrap()
}

fn fields(value: &str) -> Vec<String> {
    value
        .strip_prefix("text(")
        .and_then(|v| v.strip_suffix(')'))
        .unwrap()
        .split(',')
        .map(str::to_string)
        .collect()
}

fn grey(w: u32, h: u32, v: u8) -> Vec<u8> {
    let mut px = vec![v; (w * h * 4) as usize];
    for p in px.chunks_mut(4) {
        p[3] = 255;
    }
    px
}

fn drawn_box(text: &str) -> TextBox {
    TextBox::new(text, TextBox::DEFAULT_FAMILY)
        .and_then(|b| b.with_size(60.0))
        .and_then(|b| b.with_rotation(0.3))
        .and_then(|b| b.with_fill(0xFFFF_2000))
        .and_then(|b| b.with_outline_width(0.08))
        .unwrap()
}

#[test]
fn fotella_text_record_round_trip_is_byte_stable() {
    let op = Op::Text(sample_box());
    let value = op.serialize_value();
    assert_eq!(
        value,
        "text(Hi%2C%20Mum%20%3A%29%20100%25%20%28ok%29%3B%0Aline%20two%20%C3%A9,\
         Andale%20Mono,0.25,0.75,36,0.5,ff63001e,80000000,0.1,700,right)"
    );
    let parsed = Op::parse(OpKind::Text, &value).unwrap();
    assert_eq!(parsed, op);
    assert_eq!(parsed.serialize_value(), value);
    assert!(!value.contains("text=1"), "never the legacy app's record");
    assert_eq!(op.color_model(), None, "no colour-model marker");
}

#[test]
fn malformed_fotella_text_records_are_rejected() {
    for bad in [
        "text(a,Arial,0.5,0.5,24,0,ffffffff,ff000000,0.06,400)",
        "text(a,Arial,0.5,0.5,24,0,fffffff,ff000000,0.06,400,center)",
        "text(a,Arial,0.5,0.5,24,0,ffffffff,ff000000,0.06,400,middle)",
        "text(a%2,Arial,0.5,0.5,24,0,ffffffff,ff000000,0.06,400,center)",
        "text(a,Arial,0.5,0.5,999,0,ffffffff,ff000000,0.06,400,center)",
        "text(a,%20,0.5,0.5,24,0,ffffffff,ff000000,0.06,400,center)",
        "1;139;12;Hello Legacy;Andale Mono;0.1,0.2,0.05,0;v1,1,2,3,4,5,6,700,0,0;;",
    ] {
        assert!(Op::parse(OpKind::Text, bad).is_err(), "{bad}");
    }
}

#[test]
fn editing_the_string_touches_only_the_string_field() {
    let before = sample_box();
    let after = before.clone().with_text("Something else").unwrap();
    let (a, b) = (
        fields(&Op::Text(before).serialize_value()),
        fields(&Op::Text(after).serialize_value()),
    );
    let changed: Vec<usize> = (0..a.len()).filter(|&i| a[i] != b[i]).collect();
    assert_eq!(changed, vec![0]);
    assert_eq!(b[0], "Something%20else");
}

#[test]
fn editing_the_fill_touches_only_the_fill_field() {
    let before = sample_box();
    let after = before.clone().with_fill(0xFF00_FF00).unwrap();
    let (a, b) = (
        fields(&Op::Text(before).serialize_value()),
        fields(&Op::Text(after).serialize_value()),
    );
    let changed: Vec<usize> = (0..a.len()).filter(|&i| a[i] != b[i]).collect();
    assert_eq!(changed, vec![6]);
    assert_eq!(b[6], "ff00ff00");
}

#[test]
fn legacy_reader_decodes_the_captured_legacy_record() {
    let b = TextBox::from_legacy_record(CASE_5).unwrap();
    assert_eq!(b.text(), "Hello Legacy");
    assert_eq!(b.family(), "Andale Mono");
    assert_eq!(b.position(), [0.151423, 0.270512]);
    assert!((b.size() - 20.0).abs() < 1e-3, "0.055556 * 360 is 20 pt");
    assert_eq!(b.rotation(), 5.733205);
    assert_eq!(b.fill(), 0xFF63_001E);
    assert_eq!(b.outline(), 0xFF00_0000);
    assert_eq!(b.weight(), 700);
    assert_eq!(b.align(), TextAlign::Left);

    let wide = TextBox::from_legacy_record(CASE_6).unwrap();
    assert_eq!(
        wide.text(),
        "OVERFLOW TEST THIS STRING RUNS OFF THE FRAME EDGE"
    );
    assert_eq!(wide.position()[0], -1.532812, "x is kept unclamped");
    assert!((wide.size() - 96.0).abs() < 1e-3, "0.266667 * 360 is 96 pt");

    // The string is read by its length, so a ';' inside it does not split it.
    let semi = "1;20;7;a;b;c;d;Arial;0.5,0.5,0.1,0;v1,4294967295,4278190080,128.000000,1.000000,0.000000,0.468750,400,0,49152;;";
    assert_eq!(TextBox::from_legacy_record(semi).unwrap().text(), "a;b;c;d");

    for bad in [
        "2;139;12;Hello Legacy;Andale Mono;0.1,0.2,0.05,0;v1,1,2,3,4,5,6,700,0,0;;",
        "1;139;40;Hello Legacy;Andale Mono;0.1,0.2,0.05,0;v1,1,2,3,4,5,6,700,0,0;;",
        "1;139;12;Hello Legacy;Andale Mono;0.1,0.2,0.05;v1,1,2,3,4,5,6,700,0,0;;",
        "1;139;12;Hello Legacy;Andale Mono;0.1,0.2,0.05,0;v2,1,2,3,4,5,6,700,0,0;;",
        "1;139;12;Hello Legacy;Andale Mono;0.1,0.2,0.05,0;v1,1,2;;",
    ] {
        assert!(TextBox::from_legacy_record(bad).is_none(), "{bad}");
    }
}

#[test]
fn legacy_record_seeds_a_fotella_op_one_way() {
    let legacy_ini_text =
        format!("[test1.jpg]\r\ntext={CASE_5}\r\nbackuphash=1596\r\ntextactive=1\r\n");
    let mut ini = LosslessIni::parse(&legacy_ini_text);
    let stack = read_stack(&ini, "test1.jpg").unwrap();
    let Some(Op::Text(seeded)) = stack.get(OpKind::Text) else {
        panic!("the legacy record should seed a text op");
    };
    assert_eq!(seeded.text(), "Hello Legacy");

    // Writing stores Fotella's own record and leaves the legacy app's line alone.
    write_stack(&mut ini, "test1.jpg", &stack);
    let written = ini.to_string_lossless();
    assert!(
        written.starts_with(&legacy_ini_text),
        "the legacy app's section is untouched"
    );
    let ours = ini.section("fotella.edit:test1.jpg").unwrap();
    assert!(ours
        .get("text")
        .unwrap()
        .starts_with("text(Hello%20Legacy,"));
    assert_eq!(written.matches("text=1;").count(), 1, "never written back");

    // Deleting the box in Fotella does not bring the legacy record back.
    let mut stack = read_stack(&ini, "test1.jpg").unwrap();
    stack
        .set(Op::Text(seeded.clone().with_text("").unwrap()))
        .unwrap();
    write_stack(&mut ini, "test1.jpg", &stack);
    assert_eq!(
        read_stack(&ini, "test1.jpg").unwrap().get(OpKind::Text),
        None
    );

    // the legacy app's own "text off" switch seeds nothing.
    let off = LosslessIni::parse(&format!("[test1.jpg]\ntext={CASE_5}\ntextactive=0\n"));
    assert_eq!(
        read_stack(&off, "test1.jpg").unwrap().get(OpKind::Text),
        None
    );
}

#[test]
fn missing_font_falls_back_and_leaves_the_stored_family_unchanged() {
    let resolution = resolve_family(NO_SUCH_FAMILY);
    assert!(resolution.substituted);
    assert_eq!(resolution.requested, NO_SUCH_FAMILY);
    assert_ne!(resolution.used, NO_SUCH_FAMILY);

    let text = TextBox::new("Fallback", NO_SUCH_FAMILY)
        .and_then(|b| b.with_size(60.0))
        .unwrap();
    let stack = EditStack::from_ops([Op::Text(text)]).unwrap();
    let (w, h) = (160, 120);
    let src = grey(w, h, 90);
    let (_, _, out) = apply(&stack, w, h, &src, 0);
    if !resolution.used.is_empty() {
        assert_ne!(out, src, "the fallback face still draws");
    }

    let mut ini = LosslessIni::parse("");
    write_stack(&mut ini, "a.jpg", &stack);
    let reread = read_stack(&ini, "a.jpg").unwrap();
    let Some(Op::Text(stored)) = reread.get(OpKind::Text) else {
        panic!("text op lost");
    };
    assert_eq!(stored.family(), NO_SUCH_FAMILY);
    assert!(ini
        .to_string_lossless()
        .contains("Fotella%20No%20Such%20Family%207f3a"));
}

#[test]
fn text_render_is_deterministic() {
    let stack = EditStack::from_ops([Op::Text(drawn_box("Deterministic"))]).unwrap();
    let (w, h) = (200, 150);
    let src = grey(w, h, 120);
    let first = apply(&stack, w, h, &src, 7);
    let second = apply(&stack, w, h, &src, 7);
    assert_eq!(first, second);
    assert_eq!((first.0, first.1), (w, h), "text never changes dimensions");
    assert_ne!(first.2, src, "the box draws");
}

#[test]
fn text_is_last_in_the_pipeline() {
    assert_eq!(OpKind::ALL.last(), Some(&OpKind::Text));
    assert_eq!(OpKind::Text.key(), "text");
    assert_eq!(OpKind::Text.color_model(), None);
    assert_eq!(OpKind::Text.bounds(), None);

    // Grain runs before text, so the text pixels are never grained.
    let (w, h) = (200, 150);
    let src = grey(w, h, 120);
    let grain = Op::FilmGrain(FilmGrain::new(1.0, 42).unwrap());
    let text = Op::Text(drawn_box("Last"));
    let both = EditStack::from_ops([text.clone(), grain.clone()]).unwrap();
    let grain_only = EditStack::from_ops([grain]).unwrap();
    let text_only = EditStack::from_ops([text]).unwrap();
    let (_, _, rendered) = apply(&both, w, h, &src, 9);
    let (_, _, grained) = apply(&grain_only, w, h, &src, 9);
    let (_, _, text_after) = apply(&text_only, w, h, &grained, 9);
    assert_eq!(rendered, text_after);
    let (_, _, texted) = apply(&text_only, w, h, &src, 9);
    let (_, _, grain_after) = apply(&grain_only, w, h, &texted, 9);
    assert_ne!(rendered, grain_after, "the order is observable");
}

#[test]
fn text_renders_across_the_whole_buffer() {
    // A turned box at the centre spans rows above and below the middle, which
    // a banded render would seam.
    let stack = EditStack::from_ops([Op::Text(drawn_box("Across the seam"))]).unwrap();
    let (w, h) = (240, 160);
    let src = grey(w, h, 60);
    let (_, _, out) = apply(&stack, w, h, &src, 0);
    let row_changed = |y: u32| {
        let r = (y * w * 4) as usize..((y + 1) * w * 4) as usize;
        out[r.clone()] != src[r]
    };
    assert!((0..h / 2).any(row_changed), "drawn above the middle");
    assert!((h / 2..h).any(row_changed), "drawn below the middle");
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "Text is a whole-buffer op")]
fn banding_text_is_refused() {
    let stack = EditStack::from_ops([Op::Text(drawn_box("Banded"))]).unwrap();
    let (w, h) = (40, 20);
    let mut half = grey(w, h / 2, 60);
    apply_band(
        &stack,
        w,
        h / 2,
        &mut half,
        0,
        Band {
            top: 0,
            full_height: h,
        },
    );
}

#[test]
fn whole_sidecar_write_is_lossless_with_a_text_op() {
    let text = Op::Text(sample_box());
    let mut journal_stack = EditStack::new();
    journal_stack.set(text.clone()).unwrap();
    let entry = format!("text:{}:~", text.serialize_value());
    let sidecar = format!(
        "; a comment the legacy app never wrote\r\n\
         [test1.jpg]\r\n\
         text={CASE_5}\r\n\
         backuphash=1596\r\n\
         textactive=1\r\n\
         star=yes\r\n\
         \r\n\
         [fotella.edit:test1.jpg]\r\n\
         exposure=0.5\r\n\
         some_future_key=keep me\r\n\
         text={}\r\n\
         \r\n\
         [fotella.undo:test1.jpg]\r\n\
         0={entry}\r\n\
         \r\n\
         [album]\r\n\
         name=Holiday\r\n",
        text.serialize_value()
    );
    let mut ini = LosslessIni::parse(&sidecar);
    let stack = read_stack(&ini, "test1.jpg").unwrap();
    assert_eq!(stack.get(OpKind::Text), Some(text.clone()));
    assert_eq!(
        stack.journal(),
        journal_stack.journal(),
        "journal survives ':'"
    );
    write_stack(&mut ini, "test1.jpg", &stack);
    assert_eq!(ini.to_string_lossless(), sidecar);

    // Undo through the restored journal removes the box.
    let mut stack = stack;
    stack.undo().unwrap();
    assert_eq!(stack.get(OpKind::Text), None);
}
