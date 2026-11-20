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

/// Picasa's own record of 2026-11-16 (test1.jpg, 1024x768): 0.033333 of the image
/// height, anchored at its top-left.
const PICASA_8B: &str = "1;132;6;PICASA;Andale Mono;0.500977,0.501302,0.033333,0.000000;v1,4284678174,4278190080,128.000000,1.000000,0.000000,1.000000,400,0,49152;;";

/// The bounding box `[x0, x1, y0, y1]` of the pixels that differ from the grey
/// background.
fn ink_box(px: &[u8], w: u32, v: u8) -> [u32; 4] {
    let mut b = [u32::MAX, 0, u32::MAX, 0];
    for (i, p) in px.chunks(4).enumerate() {
        if p[0] != v || p[1] != v || p[2] != v {
            let (x, y) = (i as u32 % w, i as u32 / w);
            b = [b[0].min(x), b[1].max(x), b[2].min(y), b[3].max(y)];
        }
    }
    b
}

fn picasa_ink(w: u32, h: u32) -> [u32; 4] {
    let b = TextBox::from_legacy_record(PICASA_8B).unwrap();
    assert!(b.is_picasa_basis());
    let mut px = grey(w, h, 128);
    fotella_edit::text::render_text(&mut px, w, h, &b);
    ink_box(&px, w, 128)
}

#[test]
fn imported_picasa_box_sizes_against_the_height_and_anchors_top_left() {
    let land = picasa_ink(1024, 768);
    let port = picasa_ink(768, 1024);
    // Top-left anchor: the ink starts at the point (0.500977 * 1024 = 513,
    // 0.501302 * 768 = 385), a few pixels in, never centred on it.
    assert!(land[0] >= 505 && land[0] <= 525, "{land:?}");
    assert!(land[2] >= 380 && land[2] <= 400, "{land:?}");
    assert!(land[1] > 540, "the block runs right of the point: {land:?}");
    // Height basis: the em is 0.033333 * 768 = 25.6 px on the landscape, so the
    // block is about 19 px tall (Picasa: 19) and 5 to 6 chars wide.
    let (lw, lh) = (land[1] - land[0] + 1, land[3] - land[2] + 1);
    assert!((15..=24).contains(&lh), "landscape ink height {lh}");
    assert!((80..=100).contains(&lw), "landscape ink width {lw}");
    // The portrait is 1024 high, so the same record draws 1024/768 larger
    // (Picasa: width 118 against 88, height 25 against 19).
    let (pw, ph) = (port[1] - port[0] + 1, port[3] - port[2] + 1);
    let ratio = pw as f32 / lw as f32;
    assert!((1.25..=1.42).contains(&ratio), "width ratio {ratio}");
    assert!((20..=32).contains(&ph), "portrait ink height {ph}");
    assert!(
        port[0] >= 380 && port[0] <= 395 && port[2] >= 512 && port[2] <= 535,
        "{port:?}"
    );
}

#[test]
fn native_box_still_centres_and_uses_the_longer_side() {
    let b = TextBox::new("PICASA", "Andale Mono")
        .and_then(|b| b.with_size(12.0))
        .unwrap();
    assert!(!b.is_picasa_basis());
    let mut px = grey(1024, 768, 128);
    fotella_edit::text::render_text(&mut px, 1024, 768, &b);
    let ink = ink_box(&px, 1024, 128);
    let cx = (ink[0] + ink[1]) as f32 / 2.0 / 1024.0;
    assert!((cx - 0.5).abs() < 0.02, "centred: {ink:?}");
    assert!(ink[3] - ink[2] >= 23, "em is 12/360 of 1024: {ink:?}");
}

#[test]
fn picasa_flag_round_trips_and_native_record_stays_eleven_fields() {
    let imported = Op::Text(TextBox::from_legacy_record(PICASA_8B).unwrap());
    let value = imported.serialize_value();
    assert!(value.ends_with(",center,picasa)"), "{value}");
    let back = Op::parse(OpKind::Text, &value).unwrap();
    assert_eq!(back, imported);
    assert_eq!(back.serialize_value(), value);
    assert_eq!(fields(&Op::Text(sample_box()).serialize_value()).len(), 11);
}

#[test]
fn legacy_picasa_ini_text_seeds_a_picasa_basis_box_once() {
    let legacy = LosslessIni::parse_bytes(Some(
        format!(
            "[a.jpg]\ntext={PICASA_8B}\ntextactive=1\n[b.jpg]\ntext={PICASA_8B}\ntextactive=0\n"
        )
        .as_bytes(),
    ))
    .unwrap();
    let mut ini = LosslessIni::parse_bytes(Some(b"")).unwrap();
    let seeded = fotella_edit::seed_edits_from_legacy(&mut ini, &legacy, "a.jpg").unwrap();
    assert!(seeded.seeded() && seeded.text);
    let stack = read_stack(&ini, "a.jpg").unwrap();
    let ops = stack.ops();
    let Some(Op::Text(t)) = ops.iter().find(|o| o.kind() == OpKind::Text) else {
        panic!("no text op");
    };
    assert!(t.is_picasa_basis());
    assert_eq!(t.text(), "PICASA");
    assert!(
        !fotella_edit::seed_edits_from_legacy(&mut ini, &legacy, "a.jpg")
            .unwrap()
            .seeded()
    );
    assert!(
        !fotella_edit::seed_edits_from_legacy(&mut ini, &legacy, "b.jpg")
            .unwrap()
            .seeded()
    );
}
