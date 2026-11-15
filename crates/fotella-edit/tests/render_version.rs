//! The render version gate: frozen v1 goldens plus the versioned record.
//!
//! Render v1 is the byte-kernel pipeline in `render.rs`. Its output for a fixed
//! set of stacks is stored under `tests/goldens/render_v1/` as full bytes, and
//! `render_v1_goldens_remain_byte_exact` compares every byte. These goldens
//! were captured from the tree before the version gate existed. They are
//! frozen: if one fails, the change altered v1 output, and the answer is to
//! restore the old path or add a new render version, never to re-bless.
//!
//! The bundled-font baseline is the one recorded pre-release correction. Text
//! shipped in commit `04c1934`, so version-1 records can contain a Text op.
//! Fotella has had no release, which means no saved user library can contain
//! one. Pinning Andale Mono to embedded Liberation Mono changed only `text.rgba`
//! and `mixed.rgba`; those two files were replaced once when the bundle landed.
//! Future changes remain subject to the bump rule.

use std::path::PathBuf;

use fotella_catalog::LosslessIni;
use fotella_edit::{
    apply, read_record, read_stack, render, resolve_family, write_record, write_stack, CropRect,
    EditError, EditStack, FloatStack, Glow, Op, Patch, RenderVersion, Rendered, RetouchStack,
    Rotate, SoftFocus, StackRecord, TextBox,
};
use fotella_image::float::{geometry, tone};
use fotella_image::linear::{self, LinearImage};

const W: u32 = 64;
const H: u32 = 48;
/// Fixed source identity handed to `apply`, so film grain and retouch are
/// deterministic.
const SOURCE_ID: u64 = 0x5EED;
/// The stored family in the text goldens. Resolution pins this stable alias to
/// bundled Liberation Mono and leaves the record unchanged.
const TEXT_FAMILY: &str = "Andale Mono";

/// Deterministic 64 by 48 RGBA8 source: a gradient, some XOR structure and a
/// small dark blemish disc for retouch to heal.
fn source() -> Vec<u8> {
    let mut px = Vec::with_capacity((W * H * 4) as usize);
    for y in 0..H {
        for x in 0..W {
            let mut rgb = [
                (x * 4) as u8,
                (y * 5) as u8,
                ((x ^ y).wrapping_mul(7) & 255) as u8,
            ];
            let (dx, dy) = (x as i32 - 44, y as i32 - 16);
            if dx * dx + dy * dy <= 6 {
                rgb = [18, 18, 18];
            }
            px.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
    }
    px
}

fn text_op() -> Op {
    Op::Text(
        TextBox::new("Fotella", TEXT_FAMILY)
            .and_then(|b| b.with_size(14.0))
            .and_then(|b| b.with_position(0.5, 0.3))
            .and_then(|b| b.with_fill(0xFFFF_E000))
            .unwrap(),
    )
}

fn retouch_op() -> Op {
    let heal =
        |target: [f32; 2], source: [f32; 2]| Patch::new(target, source, 0.08, 0.5, 1.0).unwrap();
    Op::Retouch(
        RetouchStack::from_patches(vec![
            heal([45.0 / 64.0, 17.0 / 48.0], [20.0 / 64.0, 17.0 / 48.0]),
            heal([43.0 / 64.0, 15.0 / 48.0], [20.0 / 64.0, 30.0 / 48.0]),
        ])
        .unwrap()
        // The goldens were written by version 1 records and must keep rendering.
        .with_render_version(1)
        .unwrap(),
    )
}

fn geometry_ops() -> Vec<Op> {
    vec![
        Op::Rotate(Rotate::Cw90),
        Op::Crop(CropRect {
            x: 0.1,
            y: 0.15,
            w: 0.7,
            h: 0.75,
        }),
        Op::Straighten(3.5),
    ]
}

/// Every golden case, by name, as a stack.
fn cases() -> Vec<(&'static str, EditStack)> {
    let build = |ops: Vec<Op>| EditStack::from_ops(ops).unwrap();
    let mixed = vec![
        Op::Crop(CropRect {
            x: 0.05,
            y: 0.1,
            w: 0.8,
            h: 0.8,
        }),
        Op::Straighten(-2.0),
        Op::Exposure(0.6),
        retouch_op(),
        Op::SoftFocus(SoftFocus::new(0.5, 0.4, 0.5, 0.5, 0.5).unwrap()),
        Op::FilmGrain(fotella_edit::FilmGrain::new(0.4, 7).unwrap()),
        text_op(),
    ];
    vec![
        ("identity", build(vec![])),
        ("geometry", build(geometry_ops())),
        (
            "tonal",
            build(vec![
                Op::Exposure(0.8),
                Op::Contrast(1.4),
                Op::WhiteBalance(30.0),
                Op::Saturation(1.5),
                Op::FillLight(0.4),
            ]),
        ),
        (
            "spatial",
            build(vec![
                Op::Sharpen(1.2),
                Op::Glow(Glow::new(0.6, 0.5).unwrap()),
            ]),
        ),
        ("text", build(vec![text_op()])),
        ("retouch", build(vec![retouch_op()])),
        ("mixed", build(mixed)),
    ]
}

fn golden_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/goldens/render_v1")
        .join(format!("{name}.rgba"))
}

fn encode(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + rgba.len());
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.extend_from_slice(rgba);
    out
}

fn decode(bytes: &[u8]) -> (u32, u32, &[u8]) {
    let w = u32::from_le_bytes(bytes[0..4].try_into().unwrap());
    let h = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    (w, h, &bytes[8..])
}

/// Fail loudly if the stable alias stops resolving to the bundled face.
fn guard_text_font() {
    let r = resolve_family(TEXT_FAMILY);
    assert_eq!(r.requested, TEXT_FAMILY);
    assert_eq!(r.used, "Liberation Mono");
    assert!(!r.substituted, "the bundled alias is not a missing font");
}

fn needs_text(name: &str) -> bool {
    name == "text" || name == "mixed"
}

#[test]
fn render_v1_goldens_remain_byte_exact() {
    let src = source();
    let bless = std::env::var("FOTELLA_BLESS_V1_GOLDENS").as_deref() == Ok("1");
    for (name, stack) in cases() {
        if needs_text(name) {
            guard_text_font();
        }
        let (w, h, out) = apply(&stack, W, H, &src, SOURCE_ID);
        // The dispatcher must reach the same frozen path for a v1 record.
        let via_render = render(&StackRecord::V1(stack.clone()), W, H, &src, SOURCE_ID).unwrap();
        assert_eq!(
            via_render,
            Rendered::Byte {
                width: w,
                height: h,
                rgba: out.clone()
            },
            "case {name}: render() diverged from apply() for a v1 record"
        );
        let path = golden_path(name);
        if bless {
            assert!(
                !path.exists(),
                "v1 goldens are frozen: {} already exists, and a mismatch means a render version \
                 bump is required, never a re-bless",
                path.display()
            );
            std::fs::write(&path, encode(w, h, &out)).unwrap();
            continue;
        }
        let stored = std::fs::read(&path).unwrap_or_else(|e| {
            panic!("missing v1 golden {}: {e}", path.display());
        });
        let (gw, gh, gpx) = decode(&stored);
        assert_eq!((w, h), (gw, gh), "case {name}: dimensions changed");
        assert_eq!(out.len(), gpx.len(), "case {name}: length changed");
        let differing = out.iter().zip(gpx).filter(|(a, b)| a != b).count();
        let first = out.iter().zip(gpx).position(|(a, b)| a != b).map(|i| i / 4);
        assert_eq!(
            differing, 0,
            "case {name} ({w}x{h}): {differing} bytes differ from the v1 golden, first differing \
             pixel index {first:?}"
        );
    }
}

/// WI-12 (step 23): the memory route changed, the pixels did not. Every frozen
/// golden is rendered through the governed export, as the app and the print
/// path call it, and compared byte for byte.
#[test]
fn v1_export_bytes_unchanged() {
    let src = source();
    for (name, stack) in cases() {
        if needs_text(name) {
            guard_text_font();
        }
        let governor = fotella_core::MemoryGovernor::new(64 << 20).unwrap();
        let rendered = fotella_edit::render::apply_v1_export_governed(
            &stack, W, H, &src, SOURCE_ID, &governor,
        )
        .unwrap_or_else(|e| panic!("case {name}: refused: {e}"));
        let stored = std::fs::read(golden_path(name))
            .unwrap_or_else(|e| panic!("missing v1 golden for {name}: {e}"));
        let (gw, gh, gpx) = decode(&stored);
        assert_eq!(
            (rendered.width, rendered.height),
            (gw, gh),
            "case {name}: dimensions changed"
        );
        assert!(
            rendered.rgba == gpx,
            "case {name}: the governed export differs from the v1 golden"
        );
        drop(rendered);
        assert_eq!(
            governor.snapshot().active_bytes,
            0,
            "case {name}: the output lease returned"
        );
    }
}

#[test]
fn golden_cases_are_not_vacuous() {
    let src = source();
    let identity = apply(&EditStack::new(), W, H, &src, SOURCE_ID);
    assert_eq!(identity.2, src);
    for (name, stack) in cases() {
        if name == "identity" {
            continue;
        }
        if needs_text(name) {
            guard_text_font();
        }
        let out = apply(&stack, W, H, &src, SOURCE_ID);
        assert!(
            out.2 != src || (out.0, out.1) != (W, H),
            "case {name} left the source untouched"
        );
    }
}

// ------------------------------------------------------------ versioned record

const FILE: &str = "IMG_0001.JPG";
const EDIT_HEADER: &str = "[fotella.edit:IMG_0001.JPG]";

/// A sidecar with the legacy app's own keys, a comment and a blank line around the
/// photo, and `edit_body` (possibly empty) as the fotella edit section.
fn sidecar(edit_body: &str) -> String {
    format!(
        "; kept comment\n[IMG_0001.JPG]\nstar=yes\ncaption=Rooftops\n\n{EDIT_HEADER}\n{edit_body}"
    )
}

fn v2_sidecar() -> String {
    sidecar("schema_version=2\nrender_version=2\nexposure=0.5\n")
}

#[test]
fn v2_record_refused_by_byte_path() {
    let ini = LosslessIni::parse(&v2_sidecar());
    assert_eq!(
        read_stack(&ini, FILE),
        Err(EditError::WrongRenderVersion {
            expected: 1,
            found: 2
        })
    );
    let record = read_record(&ini, FILE).unwrap();
    assert_eq!(record.render_version(), RenderVersion::V2);
    assert_eq!(record.schema_version(), 2);
    let out = render(&record, W, H, &source(), SOURCE_ID).unwrap();
    assert!(matches!(out, Rendered::Float(_)), "v2 must never be Byte");
}

#[test]
fn unknown_future_render_version_is_refused() {
    let unsupported = |key: &'static str, value: &str| EditError::UnsupportedVersion {
        key,
        value: value.to_string(),
    };
    let future = LosslessIni::parse(&sidecar(
        "schema_version=6\nrender_version=6\nexposure=0.5\n",
    ));
    assert_eq!(
        read_stack(&future, FILE),
        Err(unsupported("schema_version", "6"))
    );
    assert_eq!(
        read_record(&future, FILE),
        Err(unsupported("schema_version", "6"))
    );
    let render_only = LosslessIni::parse(&sidecar("schema_version=3\nrender_version=6\n"));
    assert_eq!(
        read_record(&render_only, FILE),
        Err(unsupported("render_version", "6"))
    );
    let junk = LosslessIni::parse(&sidecar("schema_version=1\nrender_version=two\n"));
    assert_eq!(
        read_stack(&junk, FILE),
        Err(unsupported("render_version", "two"))
    );
    assert_eq!(
        read_record(&junk, FILE),
        Err(unsupported("render_version", "two"))
    );

    let mismatch = |schema: &str, render: &str| EditError::VersionMismatch {
        schema: schema.to_string(),
        render: render.to_string(),
    };
    let pair = LosslessIni::parse(&sidecar("schema_version=1\nrender_version=2\n"));
    assert_eq!(read_stack(&pair, FILE), Err(mismatch("1", "2")));
    assert_eq!(read_record(&pair, FILE), Err(mismatch("1", "2")));
    let lone = LosslessIni::parse(&sidecar("render_version=2\nexposure=0.5\n"));
    assert_eq!(read_stack(&lone, FILE), Err(mismatch("absent", "2")));
    assert_eq!(read_record(&lone, FILE), Err(mismatch("absent", "2")));
    let lone_schema = LosslessIni::parse(&sidecar("schema_version=1\n"));
    assert_eq!(
        read_record(&lone_schema, FILE),
        Err(mismatch("1", "absent"))
    );
}

#[test]
fn missing_version_is_treated_as_v1() {
    let text = sidecar("exposure=0.5\ncontrast=1.2\n");
    let ini = LosslessIni::parse(&text);
    let stack = read_stack(&ini, FILE).unwrap();
    assert_eq!(stack.ops().len(), 2);
    let record = read_record(&ini, FILE).unwrap();
    assert_eq!(record, StackRecord::V1(stack.clone()));

    let mut a = LosslessIni::parse(&text);
    write_stack(&mut a, FILE, &stack);
    assert_eq!(a.to_string_lossless(), text);
    let mut b = LosslessIni::parse(&text);
    write_record(&mut b, FILE, &record);
    assert_eq!(b.to_string_lossless(), text);
    assert!(!b.to_string_lossless().contains("render_version"));

    // An explicit 1/1 pair is also v1, and an explicit v1 write drops the keys.
    let explicit = LosslessIni::parse(&sidecar(
        "schema_version=1\nrender_version=1\nexposure=0.5\n",
    ));
    let rec = read_record(&explicit, FILE).unwrap();
    assert_eq!(rec.render_version(), RenderVersion::V1);
    let mut c = explicit.clone();
    write_record(&mut c, FILE, &rec);
    assert!(!c.to_string_lossless().contains("render_version"));
}

#[test]
fn write_stack_leaves_v2_version_keys_alone() {
    let text = v2_sidecar();
    let mut ini = LosslessIni::parse(&text);
    write_stack(
        &mut ini,
        FILE,
        &EditStack::from_ops([Op::Exposure(0.5)]).unwrap(),
    );
    let out = ini.to_string_lossless();
    assert!(out.contains("schema_version=2") && out.contains("render_version=2"));
}

#[test]
fn empty_v2_record_keeps_its_version_keys() {
    let mut ini = LosslessIni::parse("[IMG_0001.JPG]\nstar=yes\n");
    write_record(&mut ini, FILE, &StackRecord::V2(FloatStack::new()));
    let out = ini.to_string_lossless();
    assert!(out.contains("schema_version=2") && out.contains("render_version=2"));
    assert_eq!(
        read_record(&LosslessIni::parse(&out), FILE).unwrap(),
        StackRecord::V2(FloatStack::new())
    );
    // Writing the same photo back as v1 removes the keys and the empty section.
    let mut back = LosslessIni::parse(&out);
    write_record(&mut back, FILE, &StackRecord::V1(EditStack::new()));
    assert_eq!(back.to_string_lossless(), "[IMG_0001.JPG]\nstar=yes\n");
}

#[test]
fn v2_ported_ops_render_with_float_kernels() {
    let src = source();

    let contrast = FloatStack::from_ops([Op::Contrast(1.3)]).unwrap();
    let actual = render(&StackRecord::V2(contrast), W, H, &src, SOURCE_ID).unwrap();
    let mut expected = LinearImage::from_srgb8(W, H, &src).unwrap();
    tone::contrast(&mut expected, 1.3).unwrap();
    assert_eq!(actual, Rendered::Float(expected));

    let rotate = FloatStack::from_ops([Op::Rotate(Rotate::Cw90)]).unwrap();
    let actual = render(&StackRecord::V2(rotate), W, H, &src, SOURCE_ID).unwrap();
    let expected = geometry::rotate(
        &LinearImage::from_srgb8(W, H, &src).unwrap(),
        geometry::QuarterTurn::Cw90,
    );
    assert_eq!(actual, Rendered::Float(expected));
}

#[test]
fn v2_exposure_matches_float_kernel() {
    let src = source();
    let stack = FloatStack::from_ops([Op::Exposure(1.25)]).unwrap();
    let out = render(&StackRecord::V2(stack), W, H, &src, SOURCE_ID).unwrap();
    let mut expected = LinearImage::from_srgb8(W, H, &src).unwrap();
    linear::exposure(&mut expected, 1.25).unwrap();
    assert_eq!(out, Rendered::Float(expected));
}
