//! Increment 6 guard rails: frozen render-v1 hashes and version dispatch.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use fotella_catalog::LosslessIni;
use fotella_edit::{
    apply, neutral_balance_from_sample, read_record, read_stack, render, CropRect, EditError,
    EditStack, FilmGrain, FilteredBw, FloatStack, FocalBw, FrameMap, Glow, GraduatedTint, Levels,
    Op, OpKind, Patch, RedEye, Rendered, RetouchStack, Rotate, SoftFocus, StackRecord, TextBox,
    Tint,
};
use fotella_image::float::{composite, effects, geometry, tone};
use fotella_image::linear::LinearImage;

const WIDTH: u32 = 64;
const HEIGHT: u32 = 48;
const SOURCE_ID: u64 = 0xF07E_11A6_0000_0001;
const TEXT_FAMILY: &str = "Andale Mono";
const MANIFEST: &str = include_str!("goldens/render_v1_sha256/manifest.txt");
const FLOAT_ACCEPTANCE: &str = include_str!("fixtures/float_acceptance.txt");

#[derive(Debug, Clone, Copy)]
struct Tolerance {
    absolute: f32,
    relative: f32,
}

fn source() -> Vec<u8> {
    let mut rgba = Vec::with_capacity((WIDTH * HEIGHT * 4) as usize);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let mut rgb = [
                ((x * 37 + y * 11 + (x ^ y) * 3) & 255) as u8,
                ((x * 7 + y * 29 + (x.wrapping_mul(y)) % 31) & 255) as u8,
                ((x * 19 + y * 13 + (x ^ (y * 3)) * 5) & 255) as u8,
            ];
            let (eye_x, eye_y) = (x as i32 - 45, y as i32 - 16);
            if eye_x * eye_x + eye_y * eye_y <= 9 {
                rgb = [230, 28, 35];
            }
            let (spot_x, spot_y) = (x as i32 - 43, y as i32 - 31);
            if spot_x * spot_x + spot_y * spot_y <= 6 {
                rgb = [12, 12, 16];
            }
            let alpha = if x < 5 && y < 5 {
                ((x + y + 1) * 23).min(255) as u8
            } else {
                255
            };
            rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], alpha]);
        }
    }
    rgba
}

fn text_op() -> Op {
    Op::Text(
        TextBox::new("v1", TEXT_FAMILY)
            .and_then(|text| text.with_position(0.62, 0.34))
            .and_then(|text| text.with_size(28.0))
            .and_then(|text| text.with_rotation(-0.11))
            .and_then(|text| text.with_fill(0xE6F2_C14E))
            .and_then(|text| text.with_outline(0xCC18_2030))
            .and_then(|text| text.with_outline_width(0.08))
            .unwrap(),
    )
}

fn retouch_op() -> Op {
    Op::Retouch(
        RetouchStack::from_patches(vec![
            Patch::new(
                [43.0 / 64.0, 31.0 / 48.0],
                [18.0 / 64.0, 31.0 / 48.0],
                0.075,
                0.55,
                0.9,
            )
            .unwrap(),
            Patch::new(
                [41.0 / 64.0, 29.0 / 48.0],
                [22.0 / 64.0, 18.0 / 48.0],
                0.045,
                0.35,
                0.7,
            )
            .unwrap(),
        ])
        .unwrap()
        // The goldens were written by version 1 records and must keep rendering.
        .with_render_version(1)
        .unwrap(),
    )
}

fn representative_ops() -> Vec<Op> {
    vec![
        Op::Rotate(Rotate::Cw90),
        Op::Crop(CropRect {
            x: 0.09375,
            y: 0.125,
            w: 0.8125,
            h: 0.75,
        }),
        Op::Straighten(4.25),
        Op::RedEye(RedEye::new(0.85, &[[0.64, 0.23, 0.14, 0.22]]).unwrap()),
        retouch_op(),
        Op::Levels(Levels::new(0.07, 0.91).unwrap()),
        Op::Exposure(0.65),
        Op::Contrast(1.28),
        Op::FillLight(0.31),
        Op::Highlights(-0.24),
        Op::Shadows(0.27),
        Op::WhiteBalance(24.0),
        Op::ColorTemperature(-0.22),
        Op::NeutralBalance(neutral_balance_from_sample([176, 121, 84])),
        Op::Saturation(1.36),
        Op::Sharpen(0.82),
        Op::FilteredBw(FilteredBw::new([220, 156, 86], 0.74).unwrap()),
        Op::FocalBw(FocalBw::new(0.68, 0.28, 0.66, 0.43, 0.57).unwrap()),
        Op::GraduatedTint(GraduatedTint::new([82, 138, 212], 0.47, 0.38, 0.54, 0.46).unwrap()),
        Op::Sepia(0.43),
        Op::Tint(Tint::new([196, 92, 144], 0.36).unwrap()),
        Op::SoftFocus(SoftFocus::new(0.42, 0.31, 0.62, 0.56, 0.48).unwrap()),
        Op::Glow(Glow::new(0.38, 0.44).unwrap()),
        Op::FilmGrain(FilmGrain::new(0.34, 0x6A09_E667_F3BC_C909).unwrap()),
        text_op(),
    ]
}

fn cases() -> Vec<(String, EditStack)> {
    let ops = representative_ops();
    // Warmify, Invert, Posterize, Pixelate, Vignette, the five frames and the six stylise effects joined after the
    // version 1 corpus was frozen; they have their own tests (picasa_parity_v4.rs,
    // effects_tab45.rs), so the corpus omits them.
    let corpus_kinds: Vec<OpKind> = OpKind::ALL
        .into_iter()
        .filter(|k| {
            !matches!(
                k,
                OpKind::Flip
                    | OpKind::Warmify
                    | OpKind::Invert
                    | OpKind::Posterize
                    | OpKind::Pixelate
                    | OpKind::Vignette
                    | OpKind::Border
                    | OpKind::Polaroid
                    | OpKind::DropShadow
                    | OpKind::MuseumMatte
                    | OpKind::Cinemascope
                    | OpKind::Infrared
                    | OpKind::HeatMap
                    | OpKind::DuoTone
                    | OpKind::PencilSketch
                    | OpKind::Neon
                    | OpKind::ComicBook
                    | OpKind::Lomo
                    | OpKind::Holga
                    | OpKind::Hdr
                    | OpKind::Orton
                    | OpKind::Sixties
                    | OpKind::CrossProcess
                    | OpKind::Boost
                    | OpKind::Soften
                    | OpKind::FocalZoom
            )
        })
        .collect();
    assert_eq!(ops.len(), corpus_kinds.len());
    assert_eq!(
        ops.iter().map(Op::kind).collect::<Vec<_>>(),
        corpus_kinds,
        "representative operations must track OpKind::ALL in canonical order"
    );

    let mut cases = ops
        .iter()
        .cloned()
        .map(|op| {
            (
                format!("op_{}", op.kind().key()),
                EditStack::from_ops([op]).unwrap(),
            )
        })
        .collect::<Vec<_>>();

    let select = |kinds: &[OpKind]| {
        let selected = ops
            .iter()
            .filter(|op| kinds.contains(&op.kind()))
            .cloned()
            .collect::<Vec<_>>();
        EditStack::from_ops(selected).unwrap()
    };
    cases.extend([
        (
            "order_retouch_before_levels".to_string(),
            select(&[OpKind::Retouch, OpKind::Levels]),
        ),
        (
            "order_sharpen_before_film_grain".to_string(),
            select(&[OpKind::Sharpen, OpKind::FilmGrain]),
        ),
        (
            "order_soft_focus_then_glow".to_string(),
            select(&[OpKind::SoftFocus, OpKind::Glow]),
        ),
        (
            "order_text_last_over_tone_and_grain".to_string(),
            select(&[
                OpKind::Exposure,
                OpKind::Contrast,
                OpKind::Tint,
                OpKind::FilmGrain,
                OpKind::Text,
            ]),
        ),
        (
            "full_stack_canonical".to_string(),
            EditStack::from_ops(ops).unwrap(),
        ),
    ]);
    cases
}

fn parse_manifest() -> BTreeMap<&'static str, (u32, u32, &'static str)> {
    MANIFEST
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let fields = line.split_ascii_whitespace().collect::<Vec<_>>();
            assert_eq!(fields.len(), 4, "malformed v1 manifest line: {line}");
            let width = fields[1].parse().unwrap();
            let height = fields[2].parse().unwrap();
            (fields[0], (width, height, fields[3]))
        })
        .collect()
}

fn render_v1(stack: &EditStack) -> (u32, u32, Vec<u8>) {
    let source = source();
    let direct = apply(stack, WIDTH, HEIGHT, &source, SOURCE_ID);
    let dispatched = render(
        &StackRecord::V1(stack.clone()),
        WIDTH,
        HEIGHT,
        &source,
        SOURCE_ID,
    )
    .unwrap();
    assert_eq!(
        dispatched,
        Rendered::Byte {
            width: direct.0,
            height: direct.1,
            rgba: direct.2.clone(),
        },
        "a v1 record did not use the byte renderer"
    );
    direct
}

#[test]
fn render_v1_sha256_corpus_is_byte_exact() {
    let cases = cases();
    if std::env::var("FOTELLA_PRINT_V1_SHA256").as_deref() == Ok("1") {
        for (name, stack) in cases {
            let (width, height, rgba) = render_v1(&stack);
            eprintln!(
                "{name} {width} {height} {}",
                sha256_render(width, height, &rgba)
            );
        }
        return;
    }

    let manifest = parse_manifest();
    let names = cases
        .iter()
        .map(|(name, _)| name.as_str())
        .collect::<BTreeSet<_>>();
    assert_eq!(manifest.len(), 30, "the v1 manifest must hold 30 goldens");
    assert_eq!(
        names,
        manifest.keys().copied().collect(),
        "the manifest and generated cases differ"
    );

    for (name, stack) in cases {
        let (width, height, rgba) = render_v1(&stack);
        let digest = sha256_render(width, height, &rgba);
        let &(expected_width, expected_height, artifact) = manifest.get(name.as_str()).unwrap();
        let artifact_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/goldens/render_v1_sha256")
            .join(artifact);
        let expected_digest = std::fs::read_to_string(&artifact_path)
            .unwrap_or_else(|error| panic!("missing golden {}: {error}", artifact_path.display()));
        let expected_digest = expected_digest.trim();
        assert_eq!(
            expected_digest.len(),
            64,
            "malformed SHA-256 in {}",
            artifact_path.display()
        );
        assert_eq!(
            (width, height),
            (expected_width, expected_height),
            "v1 dimensions changed for {name}"
        );
        assert_eq!(digest, expected_digest, "v1 bytes changed for {name}");
    }
}

#[test]
fn every_single_operation_golden_changes_the_source() {
    let source = source();
    for (name, stack) in cases().into_iter().take(OpKind::ALL.len()) {
        let (width, height, rgba) = render_v1(&stack);
        assert!(
            (width, height) != (WIDTH, HEIGHT) || rgba != source,
            "{name} is a vacuous golden"
        );
    }
}

#[test]
fn missing_version_defaults_to_v1_and_render_versions_stay_isolated() {
    const FILE: &str = "fixture.png";
    let legacy = LosslessIni::parse("[fotella.edit:fixture.png]\nexposure=0.65\n");
    let legacy_stack = read_stack(&legacy, FILE).unwrap();
    let legacy_record = read_record(&legacy, FILE).unwrap();
    assert_eq!(legacy_record, StackRecord::V1(legacy_stack));
    assert!(matches!(
        render(&legacy_record, WIDTH, HEIGHT, &source(), SOURCE_ID).unwrap(),
        Rendered::Byte { .. }
    ));

    let v2 = LosslessIni::parse(
        "[fotella.edit:fixture.png]\nschema_version=2\nrender_version=2\nexposure=0.65\n",
    );
    assert_eq!(
        read_stack(&v2, FILE),
        Err(EditError::WrongRenderVersion {
            expected: 1,
            found: 2,
        })
    );
    let v2_record = read_record(&v2, FILE).unwrap();
    assert!(matches!(
        render(&v2_record, WIDTH, HEIGHT, &source(), SOURCE_ID).unwrap(),
        Rendered::Float(_)
    ));

    let v1_exposure = StackRecord::V1(EditStack::from_ops([Op::Exposure(0.65)]).unwrap());
    let v2_exposure = StackRecord::V2(FloatStack::from_ops([Op::Exposure(0.65)]).unwrap());
    assert!(matches!(
        render(&v1_exposure, WIDTH, HEIGHT, &source(), SOURCE_ID).unwrap(),
        Rendered::Byte { .. }
    ));
    assert!(matches!(
        render(&v2_exposure, WIDTH, HEIGHT, &source(), SOURCE_ID).unwrap(),
        Rendered::Float(_)
    ));
}

fn float_tolerance() -> Tolerance {
    let values = FLOAT_ACCEPTANCE
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            line.split_once('=')
                .expect("malformed float acceptance fixture")
        })
        .map(|(key, value)| (key.trim(), value.trim().parse::<f32>().unwrap()))
        .collect::<BTreeMap<_, _>>();
    assert_eq!(values.len(), 2, "unexpected float acceptance fixture keys");
    Tolerance {
        absolute: values["absolute_tolerance"],
        relative: values["relative_tolerance"],
    }
}

fn assert_float_image_close(
    case: &str,
    actual: &LinearImage,
    expected: &LinearImage,
    tolerance: Tolerance,
) -> (f32, f32) {
    assert_eq!(
        (actual.width(), actual.height()),
        (expected.width(), expected.height()),
        "{case}: float dimensions differ"
    );
    let (mut max_absolute, mut max_relative) = (0.0f32, 0.0f32);
    for (pixel_index, (actual_pixel, expected_pixel)) in
        actual.pixels().iter().zip(expected.pixels()).enumerate()
    {
        for channel in 0..4 {
            let actual_value = actual_pixel[channel];
            let expected_value = expected_pixel[channel];
            let scale = actual_value.abs().max(expected_value.abs());
            let delta = (actual_value - expected_value).abs();
            let allowed = tolerance.absolute + tolerance.relative * scale;
            max_absolute = max_absolute.max(delta);
            if scale > 0.0 {
                max_relative = max_relative.max(delta / scale);
            }
            assert!(
                delta <= allowed,
                "{case}: pixel {pixel_index} channel {channel}: actual {actual_value}, expected \
                 {expected_value}, allowed error {allowed}"
            );
        }
    }
    (max_absolute, max_relative)
}

fn alpha_bits(image: &LinearImage) -> Vec<u32> {
    image
        .pixels()
        .iter()
        .map(|pixel| pixel[3].to_bits())
        .collect()
}

fn crop_bounds(image: &LinearImage, rect: CropRect) -> (u32, u32, u32, u32) {
    let (width, height) = (image.width(), image.height());
    let x = (rect.x * width as f32)
        .round()
        .clamp(0.0, (width - 1) as f32) as u32;
    let y = (rect.y * height as f32)
        .round()
        .clamp(0.0, (height - 1) as f32) as u32;
    let width = ((rect.w * width as f32).round() as u32).clamp(1, width - x);
    let height = ((rect.h * height as f32).round() as u32).clamp(1, height - y);
    (x, y, width, height)
}

fn apply_direct_float(ops: &[Op], source: &[u8]) -> LinearImage {
    let stack = EditStack::from_ops(ops.iter().cloned()).unwrap();
    let ops = stack.ops();
    let frame = FrameMap::new(&stack, WIDTH, HEIGHT);
    let mut image = LinearImage::from_srgb8(WIDTH, HEIGHT, source).unwrap();

    for op in &ops {
        let alpha_before = alpha_bits(&image);
        match op {
            Op::Rotate(turn) => {
                let turn = match turn {
                    Rotate::None => continue,
                    Rotate::Cw90 => geometry::QuarterTurn::Cw90,
                    Rotate::Cw180 => geometry::QuarterTurn::Cw180,
                    Rotate::Cw270 => geometry::QuarterTurn::Cw270,
                };
                image = geometry::rotate(&image, turn);
            }
            Op::Flip(f) => image = geometry::flip(&image, f.h, f.v),
            Op::Crop(rect) => {
                let (x, y, width, height) = crop_bounds(&image, *rect);
                image = geometry::crop(&image, x, y, width, height).unwrap();
            }
            Op::Straighten(degrees) => image = geometry::straighten(&image, *degrees).unwrap(),
            Op::RedEye(red_eye) => {
                effects::red_eye(&mut image, red_eye.strength(), red_eye.regions()).unwrap();
            }
            Op::Retouch(retouch) => {
                assert_eq!(frame.current_size(), (image.width(), image.height()));
                for patch in retouch.patches() {
                    if frame.status(patch).heals() {
                        composite::retouch_patch(
                            &mut image,
                            frame.to_current(patch.target()),
                            frame.to_current(patch.source()),
                            frame.radius_px(patch.radius()),
                            patch.feather(),
                            patch.opacity(),
                        )
                        .unwrap();
                    }
                }
            }
            Op::Levels(levels) => {
                tone::levels(&mut image, levels.black(), levels.white()).unwrap();
            }
            Op::Exposure(stops) => tone::exposure(&mut image, *stops).unwrap(),
            Op::Contrast(multiplier) => tone::contrast(&mut image, *multiplier).unwrap(),
            Op::FillLight(amount) => tone::fill_light(&mut image, *amount).unwrap(),
            Op::Highlights(amount) => tone::highlights(&mut image, *amount).unwrap(),
            Op::Shadows(amount) => tone::shadows(&mut image, *amount).unwrap(),
            Op::WhiteBalance(shift) => tone::white_balance(&mut image, *shift).unwrap(),
            Op::ColorTemperature(amount) => {
                tone::color_temperature(&mut image, *amount).unwrap();
            }
            Op::NeutralBalance(balance) => tone::neutral_balance(&mut image, *balance).unwrap(),
            Op::Saturation(multiplier) => tone::saturation(&mut image, *multiplier).unwrap(),
            Op::Sharpen(amount) => effects::sharpen(&mut image, *amount).unwrap(),
            Op::FilteredBw(filtered) => {
                effects::filtered_bw(&mut image, filtered.color(), filtered.amount()).unwrap();
            }
            Op::FocalBw(focal) => effects::focal_bw(
                &mut image,
                focal.amount(),
                focal.size(),
                focal.sharpness(),
                focal.centre(),
            )
            .unwrap(),
            Op::GraduatedTint(tint) => effects::graduated_tint(
                &mut image,
                tint.color(),
                tint.amount(),
                tint.shade(),
                tint.feather(),
                tint.split(),
            )
            .unwrap(),
            Op::Sepia(amount) => effects::sepia(&mut image, *amount).unwrap(),
            Op::Warmify(amount) => effects::warmify(&mut image, *amount).unwrap(),
            Op::Invert(amount) => effects::invert(&mut image, *amount).unwrap(),
            Op::Posterize(levels) => effects::posterize(&mut image, *levels).unwrap(),
            Op::Pixelate(fraction) => effects::pixelate(&mut image, *fraction).unwrap(),
            Op::Infrared(a) => effects::infrared(&mut image, *a).unwrap(),
            Op::HeatMap(a) => effects::heat_map(&mut image, *a).unwrap(),
            Op::DuoTone(a) => effects::duo_tone(&mut image, *a).unwrap(),
            Op::PencilSketch(a) => effects::pencil_sketch(&mut image, *a).unwrap(),
            Op::Neon(a) => effects::neon(&mut image, *a).unwrap(),
            Op::ComicBook(a) => effects::comic_book(&mut image, *a).unwrap(),
            Op::Boost(a) => {
                effects::local_look(&mut image, fotella_image::LocalLook::Boost, *a).unwrap();
            }
            Op::CrossProcess(a) => {
                effects::local_look(&mut image, fotella_image::LocalLook::CrossProcess, *a)
                    .unwrap();
            }
            Op::Sixties(a) => {
                effects::local_look(&mut image, fotella_image::LocalLook::Sixties, *a).unwrap();
            }
            Op::Lomo(a) => effects::lomo(&mut image, *a).unwrap(),
            Op::Soften(a) => {
                effects::blur_look(&mut image, fotella_image::BlurLook::Soften, *a).unwrap();
            }
            Op::Orton(a) => {
                effects::blur_look(&mut image, fotella_image::BlurLook::Orton, *a).unwrap();
            }
            Op::Hdr(a) => effects::blur_look(&mut image, fotella_image::BlurLook::Hdr, *a).unwrap(),
            Op::Holga(a) => {
                effects::blur_look(&mut image, fotella_image::BlurLook::Holga, *a).unwrap();
            }
            Op::FocalZoom(a) => effects::focal_zoom(&mut image, *a).unwrap(),
            Op::Vignette(v) => {
                effects::vignette(&mut image, v.amount(), v.size(), v.color()).unwrap();
            }
            Op::Border(_)
            | Op::Polaroid(_)
            | Op::DropShadow(_)
            | Op::MuseumMatte(_)
            | Op::Cinemascope(_) => {
                let layout = op.frame_layout(image.width(), image.height()).unwrap();
                effects::frame(&mut image, &layout).unwrap();
            }
            Op::Tint(tint) => effects::tint(&mut image, tint.color(), tint.amount()).unwrap(),
            Op::SoftFocus(focus) => effects::soft_focus(
                &mut image,
                focus.amount(),
                focus.size(),
                focus.sharpness(),
                focus.centre(),
            )
            .unwrap(),
            Op::Glow(glow) => {
                effects::glow(&mut image, glow.intensity(), glow.radius()).unwrap();
            }
            Op::FilmGrain(grain) => {
                effects::film_grain(&mut image, grain.amount(), grain.seed(), SOURCE_ID).unwrap();
            }
            Op::Text(text) => fotella_edit::text::render_text_float(&mut image, text),
        }

        if !matches!(
            op,
            Op::Rotate(_) | Op::Flip(_) | Op::Crop(_) | Op::Straighten(_) | Op::Text(_)
        ) {
            assert_eq!(
                alpha_bits(&image),
                alpha_before,
                "{} changed alpha",
                op.kind().key()
            );
        }
    }
    image
}

fn full_stack_cases() -> Vec<(&'static str, Vec<Op>)> {
    let base = representative_ops();
    let variant = |turn, crop| {
        base.iter()
            .cloned()
            .map(|op| match op {
                Op::Rotate(_) => Op::Rotate(turn),
                Op::Crop(_) => Op::Crop(crop),
                other => other,
            })
            .collect()
    };
    vec![
        ("full_stack_canonical", base.clone()),
        (
            "full_stack_cw180_wide_crop",
            variant(
                Rotate::Cw180,
                CropRect {
                    x: 0.046875,
                    y: 0.1875,
                    w: 0.875,
                    h: 0.6875,
                },
            ),
        ),
        (
            "full_stack_cw270_tall_crop",
            variant(
                Rotate::Cw270,
                CropRect {
                    x: 0.125,
                    y: 0.0625,
                    w: 0.71875,
                    h: 0.84375,
                },
            ),
        ),
    ]
}

#[test]
fn rotate_and_crop_permutations_are_exact() {
    let source = source();
    let crops = [
        CropRect {
            x: 0.0,
            y: 0.0,
            w: 0.75,
            h: 0.75,
        },
        CropRect {
            x: 0.125,
            y: 0.1875,
            w: 0.6875,
            h: 0.625,
        },
    ];
    for turn in [Rotate::None, Rotate::Cw90, Rotate::Cw180, Rotate::Cw270] {
        for crop in crops {
            let ops = [Op::Rotate(turn), Op::Crop(crop)];
            let actual = render(
                &StackRecord::V2(FloatStack::from_ops(ops.clone()).unwrap()),
                WIDTH,
                HEIGHT,
                &source,
                SOURCE_ID,
            )
            .unwrap();
            let Rendered::Float(actual) = actual else {
                panic!("v2 geometry reached the byte renderer");
            };
            let expected = apply_direct_float(&ops, &source);
            assert_eq!(actual, expected, "turn {turn:?}, crop {crop:?}");
        }
    }
}

#[test]
fn float_full_stack_matches_operation_references() {
    let tolerance = float_tolerance();
    let source = source();

    for (case, ops) in full_stack_cases() {
        let actual = render(
            &StackRecord::V2(FloatStack::from_ops(ops.clone()).unwrap()),
            WIDTH,
            HEIGHT,
            &source,
            SOURCE_ID,
        )
        .unwrap();
        let Rendered::Float(actual) = actual else {
            panic!("render version 2 reached the byte renderer");
        };
        let expected = apply_direct_float(&ops, &source);
        let (max_absolute, max_relative) =
            assert_float_image_close(case, &actual, &expected, tolerance);
        assert_eq!(
            alpha_bits(&actual),
            alpha_bits(&expected),
            "{case}: graph and direct alpha differ"
        );
        eprintln!(
            "FLOAT_DELTA {case} max_absolute={max_absolute:.9e} max_relative={max_relative:.9e} \
             tolerance_absolute={:.9e} tolerance_relative={:.9e}",
            tolerance.absolute, tolerance.relative
        );

        let mut previous_graph: Option<LinearImage> = None;
        for end in 1..=ops.len() {
            let prefix = &ops[..end];
            let graph = render(
                &StackRecord::V2(FloatStack::from_ops(prefix.iter().cloned()).unwrap()),
                WIDTH,
                HEIGHT,
                &source,
                SOURCE_ID,
            )
            .unwrap();
            let Rendered::Float(graph) = graph else {
                panic!("{case}: prefix {end} reached the byte renderer");
            };
            let direct = apply_direct_float(prefix, &source);
            assert_eq!(
                alpha_bits(&graph),
                alpha_bits(&direct),
                "{case}: prefix {} alpha differs from its direct kernel",
                prefix[end - 1].kind().key()
            );
            if matches!(prefix[end - 1], Op::Text(_)) {
                let before = previous_graph.as_ref().unwrap();
                assert_eq!(
                    (graph.width(), graph.height()),
                    (before.width(), before.height())
                );
                for (pixel_index, (after, before)) in
                    graph.pixels().iter().zip(before.pixels()).enumerate()
                {
                    assert!(
                        after[3] >= before[3],
                        "{case}: text lowered alpha at pixel {pixel_index}"
                    );
                }
            }
            previous_graph = Some(graph);
        }
    }
}

fn sha256_render(width: u32, height: u32, rgba: &[u8]) -> String {
    let mut bytes = Vec::with_capacity(8 + rgba.len());
    bytes.extend_from_slice(&width.to_le_bytes());
    bytes.extend_from_slice(&height.to_le_bytes());
    bytes.extend_from_slice(rgba);
    sha256(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn sha256(input: &[u8]) -> [u8; 32] {
    const INITIAL: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];
    const ROUND: [u32; 64] = [
        0x428a_2f98,
        0x7137_4491,
        0xb5c0_fbcf,
        0xe9b5_dba5,
        0x3956_c25b,
        0x59f1_11f1,
        0x923f_82a4,
        0xab1c_5ed5,
        0xd807_aa98,
        0x1283_5b01,
        0x2431_85be,
        0x550c_7dc3,
        0x72be_5d74,
        0x80de_b1fe,
        0x9bdc_06a7,
        0xc19b_f174,
        0xe49b_69c1,
        0xefbe_4786,
        0x0fc1_9dc6,
        0x240c_a1cc,
        0x2de9_2c6f,
        0x4a74_84aa,
        0x5cb0_a9dc,
        0x76f9_88da,
        0x983e_5152,
        0xa831_c66d,
        0xb003_27c8,
        0xbf59_7fc7,
        0xc6e0_0bf3,
        0xd5a7_9147,
        0x06ca_6351,
        0x1429_2967,
        0x27b7_0a85,
        0x2e1b_2138,
        0x4d2c_6dfc,
        0x5338_0d13,
        0x650a_7354,
        0x766a_0abb,
        0x81c2_c92e,
        0x9272_2c85,
        0xa2bf_e8a1,
        0xa81a_664b,
        0xc24b_8b70,
        0xc76c_51a3,
        0xd192_e819,
        0xd699_0624,
        0xf40e_3585,
        0x106a_a070,
        0x19a4_c116,
        0x1e37_6c08,
        0x2748_774c,
        0x34b0_bcb5,
        0x391c_0cb3,
        0x4ed8_aa4a,
        0x5b9c_ca4f,
        0x682e_6ff3,
        0x748f_82ee,
        0x78a5_636f,
        0x84c8_7814,
        0x8cc7_0208,
        0x90be_fffa,
        0xa450_6ceb,
        0xbef9_a3f7,
        0xc671_78f2,
    ];

    let bit_len = (input.len() as u64).wrapping_mul(8);
    let mut padded = input.to_vec();
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let mut state = INITIAL;
    for chunk in padded.as_chunks::<64>().0 {
        let mut words = [0u32; 64];
        for (index, word) in words.iter_mut().take(16).enumerate() {
            *word = u32::from_be_bytes(chunk[index * 4..index * 4 + 4].try_into().unwrap());
        }
        for index in 16..64 {
            let s0 = words[index - 15].rotate_right(7)
                ^ words[index - 15].rotate_right(18)
                ^ (words[index - 15] >> 3);
            let s1 = words[index - 2].rotate_right(17)
                ^ words[index - 2].rotate_right(19)
                ^ (words[index - 2] >> 10);
            words[index] = words[index - 16]
                .wrapping_add(s0)
                .wrapping_add(words[index - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for index in 0..64 {
            let sum1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let choose = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(sum1)
                .wrapping_add(choose)
                .wrapping_add(ROUND[index])
                .wrapping_add(words[index]);
            let sum0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let majority = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = sum0.wrapping_add(majority);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        for (slot, value) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *slot = slot.wrapping_add(value);
        }
    }

    let mut digest = [0u8; 32];
    for (chunk, value) in digest.as_chunks_mut::<4>().0.iter_mut().zip(state) {
        chunk.copy_from_slice(&value.to_be_bytes());
    }
    digest
}

#[test]
fn local_sha256_matches_published_vector() {
    assert_eq!(
        sha256(b"abc"),
        [
            0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae,
            0x22, 0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61,
            0xf2, 0x00, 0x15, 0xad,
        ]
    );
}
