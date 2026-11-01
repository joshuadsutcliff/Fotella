//! RAW develop recipe persistence in the render v2 record.
//!
//! The develop is split into `plan` (decides) and `develop` (applies). These
//! tests prove a recipe stored in the sidecar re-develops the photo bit for bit.

use std::path::PathBuf;
use std::time::Instant;

use fotella_catalog::LosslessIni;
use fotella_edit::{read_record, write_record, FloatStack, Op, StackRecord};
use fotella_image::linear::LinearImage;
use fotella_image::raw::{develop, develop_as_shot, plan};
use fotella_image::{
    CfaPattern, ColorMatrix, DevelopError, MatrixRule, RawDevelopRecipe, RawFrame, RawPixels,
    SampleLayout, WhiteBalanceSource,
};

const FILE: &str = "IMG_0001.DNG";
const D65_MATRIX: [f32; 9] = [
    0.6722, -0.0635, -0.0963, -0.4287, 1.2460, 0.2028, -0.0908, 0.2162, 0.5668,
];
const A_MATRIX: [f32; 9] = [0.7, -0.1, -0.05, -0.45, 1.3, 0.15, -0.12, 0.3, 0.45];

fn hash(x: u32, y: u32) -> u32 {
    let mut h = x.wrapping_mul(0x9E37_79B1) ^ y.wrapping_mul(0x85EB_CA6B);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^ (h >> 12)
}

fn frame_with(
    width: u32,
    height: u32,
    wb: [f32; 4],
    matrices: Vec<ColorMatrix>,
    sample: impl Fn(u32, u32, u8) -> u16,
) -> RawFrame {
    let colors = [0u8, 1, 1, 2];
    let mut px = Vec::with_capacity((width * height) as usize);
    for y in 0..height {
        for x in 0..width {
            px.push(sample(x, y, colors[((y % 2) * 2 + x % 2) as usize]));
        }
    }
    RawFrame {
        width,
        height,
        bits_per_sample: 14,
        channels: 1,
        layout: SampleLayout::Cfa(CfaPattern {
            name: "RGGB".into(),
            width: 2,
            height: 2,
            colors: colors.to_vec(),
        }),
        black_levels: vec![512.0; 4],
        white_levels: vec![16383; 4],
        wb_coeffs: wb,
        color_matrices: matrices,
        orientation: 1,
        make: "Synthetic".into(),
        model: "Test 1".into(),
        pixels: RawPixels::U16(px),
    }
}

fn two_matrices() -> Vec<ColorMatrix> {
    vec![
        ColorMatrix {
            illuminant: 17,
            xyz_to_cam: A_MATRIX.to_vec(),
        },
        ColorMatrix {
            illuminant: 21,
            xyz_to_cam: D65_MATRIX.to_vec(),
        },
    ]
}

/// A gradient with hashed texture, so demosaic is exercised.
fn textured(width: u32, height: u32, wb: [f32; 4], matrices: Vec<ColorMatrix>) -> RawFrame {
    frame_with(width, height, wb, matrices, |x, y, c| {
        let base = 1000 + (x * 700 / width.max(1)) + (y * 500 / height.max(1)) + u32::from(c) * 300;
        (base + hash(x, y) % 600).min(16383) as u16
    })
}

fn synthetic() -> RawFrame {
    textured(16, 12, [2.0, 1.0, 1.5, f32::NAN], two_matrices())
}

fn bits(img: &LinearImage) -> Vec<u32> {
    img.pixels()
        .iter()
        .flat_map(|p| p.iter().map(|c| c.to_bits()))
        .collect()
}

fn sidecar_round_trip(recipe: &RawDevelopRecipe) -> (String, RawDevelopRecipe) {
    let mut stack = FloatStack::new();
    stack.set(Op::Exposure(0.5)).unwrap();
    stack.set_raw_develop(Some(recipe.clone()));
    let mut ini = LosslessIni::parse("; kept comment\n[IMG_0001.DNG]\nstar=yes\n");
    write_record(&mut ini, FILE, &StackRecord::V2(stack));
    let text = ini.to_string_lossless();
    let reread = LosslessIni::parse(&text);
    match read_record(&reread, FILE).unwrap() {
        StackRecord::V2(s) => (text, s.raw_develop().cloned().expect("recipe")),
        other => panic!("expected V2, got {other:?}"),
    }
}

#[test]
fn raw_develop_recipe_reopens_identically() {
    let frame = synthetic();
    let (image, recipe) = develop_as_shot(&frame, "test-decoder").unwrap();

    let mut stack = FloatStack::new();
    stack.set(Op::Exposure(0.5)).unwrap();
    stack.set_raw_develop(Some(recipe.clone()));
    let record = StackRecord::V2(stack);
    let mut ini = LosslessIni::parse("; kept comment\n[IMG_0001.DNG]\nstar=yes\n");
    write_record(&mut ini, FILE, &record);
    let text = ini.to_string_lossless();
    assert!(text.contains("; kept comment") && text.contains("star=yes"));

    let mut reread = LosslessIni::parse(&text);
    let back = read_record(&reread, FILE).unwrap();
    assert_eq!(back, record);
    let StackRecord::V2(back_stack) = &back else {
        panic!("expected V2")
    };
    assert!(back_stack.get(fotella_edit::OpKind::Exposure).is_some());
    let reread_recipe = back_stack.raw_develop().expect("recipe").clone();
    assert_eq!(reread_recipe, recipe);

    let again = develop(&frame, &reread_recipe).unwrap();
    let (a, b) = (bits(&image), bits(&again));
    assert_eq!(a.len(), b.len());
    let differing = image
        .pixels()
        .iter()
        .zip(again.pixels())
        .filter(|(p, q)| {
            p.iter()
                .zip(q.iter())
                .any(|(x, y)| x.to_bits() != y.to_bits())
        })
        .count();
    eprintln!("differing pixels: {differing} of {}", image.pixels().len());
    assert_eq!(differing, 0);

    write_record(&mut reread, FILE, &back);
    assert_eq!(
        reread.to_string_lossless(),
        text,
        "second write is byte-stable"
    );
}

#[test]
fn raw_develop_without_white_balance_uses_stated_d65_fallback() {
    let frame = textured(16, 12, [f32::NAN; 4], two_matrices());
    let (image, recipe) = develop_as_shot(&frame, "t").unwrap();
    assert_eq!(recipe.wb_source, WhiteBalanceSource::FallbackD65);
    assert_eq!(recipe.cct_kelvin, Some(6504.0));
    assert!(image.pixels().iter().flatten().all(|c| c.is_finite()));
    let (text, back) = sidecar_round_trip(&recipe);
    assert!(text.contains("raw.wb_source=fallback_d65"));
    assert_eq!(back.wb_source, WhiteBalanceSource::FallbackD65);
    assert_eq!(back, recipe);
}

#[test]
fn raw_develop_single_matrix_file_develops() {
    let matrices = vec![ColorMatrix {
        illuminant: 21,
        xyz_to_cam: D65_MATRIX.to_vec(),
    }];
    let frame = textured(16, 12, [2.0, 1.0, 1.5, f32::NAN], matrices);
    let (image, recipe) = develop_as_shot(&frame, "t").unwrap();
    assert_eq!(recipe.matrix_rule, MatrixRule::Single);
    assert_eq!(recipe.matrix_weight, 1.0);
    assert!(image.pixels().iter().flatten().all(|c| c.is_finite()));
}

#[test]
fn raw_develop_levels_land_neutral_patch() {
    let wb = [2.0f32, 1.0, 1.5, f32::NAN];
    let gains = [wb[0] / wb[1], 1.0, wb[2] / wb[1]];
    let neutral = gains.map(|g| 1.0 / g);
    let (black, white) = (512.0f32, 16383.0f32);
    let frame = frame_with(16, 12, wb, two_matrices(), |_, _, c| {
        (black + 0.18 * (white - black) * neutral[c as usize]).round() as u16
    });
    let (image, recipe) = develop_as_shot(&frame, "t").unwrap();
    let (w, h) = (image.width() as usize, image.height() as usize);
    for y in 2..h - 2 {
        for x in 2..w - 2 {
            let p = image.pixels()[y * w + x];
            for c in &p[..3] {
                assert!((c - 0.18).abs() < 2e-3, "({x},{y}) = {p:?}");
            }
        }
    }
    // Teeth: ignoring the black level moves the patch well off 0.18.
    let mut no_black = recipe.clone();
    no_black.black_levels = vec![0.0; recipe.black_levels.len()];
    let off = develop(&frame, &no_black).unwrap();
    let p = off.pixels()[6 * w + 6];
    assert!(
        p[..3].iter().any(|c| (c - 0.18).abs() > 0.01),
        "black-ignored patch still neutral: {p:?}"
    );
}

#[test]
fn raw_develop_is_deterministic() {
    let frame = synthetic();
    let recipe = plan(&frame, "t").unwrap();
    assert_eq!(
        bits(&develop(&frame, &recipe).unwrap()),
        bits(&develop(&frame, &recipe).unwrap())
    );
    let mut changed = frame.clone();
    if let RawPixels::U16(px) = &mut changed.pixels {
        px[5 * 16 + 7] = px[5 * 16 + 7].wrapping_add(2000).min(16383);
    }
    assert_ne!(
        bits(&develop(&frame, &recipe).unwrap()),
        bits(&develop(&changed, &recipe).unwrap())
    );
}

#[test]
fn raw_develop_refuses_inconsistent_frames() {
    let mut short = synthetic();
    if let RawPixels::U16(px) = &mut short.pixels {
        px.pop();
    }
    assert!(matches!(
        plan(&short, "t"),
        Err(DevelopError::Inconsistent(_))
    ));

    let mut flat = synthetic();
    flat.white_levels = vec![512; 4];
    assert!(matches!(
        plan(&flat, "t"),
        Err(DevelopError::Inconsistent(_))
    ));

    let mut three = synthetic();
    three.black_levels = vec![512.0; 3];
    assert!(matches!(
        plan(&three, "t"),
        Err(DevelopError::Inconsistent(_))
    ));

    // A NaN float sample must be refused, not clipped to white.
    let mut nan = synthetic();
    let mut samples: Vec<f32> = match &nan.pixels {
        RawPixels::U16(px) => px.iter().map(|&v| f32::from(v)).collect(),
        RawPixels::F32(px) => px.clone(),
    };
    samples[5] = f32::NAN;
    nan.pixels = RawPixels::F32(samples);
    let nan_recipe = plan(&nan, "t").unwrap();
    assert!(matches!(
        develop(&nan, &nan_recipe),
        Err(DevelopError::Inconsistent(_))
    ));

    let recipe = plan(&synthetic(), "t").unwrap();
    let wide = textured(18, 12, [2.0, 1.0, 1.5, f32::NAN], two_matrices());
    assert!(matches!(
        develop(&wide, &recipe),
        Err(DevelopError::RecipeMismatch(_))
    ));

    // A truncated stored recipe is a hard error on read.
    let (text, _) = sidecar_round_trip(&recipe);
    let truncated: String = text
        .lines()
        .filter(|l| !l.starts_with("raw.end="))
        .map(|l| format!("{l}\n"))
        .collect();
    assert_ne!(truncated, text);
    let ini = LosslessIni::parse(&truncated);
    assert!(matches!(
        read_record(&ini, FILE),
        Err(fotella_edit::EditError::RawRecipe(_))
    ));
}

#[test]
fn raw_develop_real_dng_reopens_identically() {
    let (Some(dng), Some(worker)) = (
        std::env::var_os("FOTELLA_RAW_DNG").map(PathBuf::from),
        std::env::var_os("FOTELLA_RAW_WORKER").map(PathBuf::from),
    ) else {
        eprintln!("skipped: set FOTELLA_RAW_DNG and FOTELLA_RAW_WORKER");
        return;
    };
    if !dng.exists() || !worker.exists() {
        eprintln!("skipped: {dng:?} or {worker:?} does not exist");
        return;
    }
    let governor = fotella_core::MemoryGovernor::new(1 << 30).unwrap();
    let decoder = fotella_image::IsolatedRawDecoder::with_governor(
        worker,
        fotella_image::WorkerLimits::default(),
        governor,
    );
    let (source, _) = decoder.decode_source(&dng).expect("decode");
    for d in &source.diagnostics {
        eprintln!("contract diagnostic: {}", d.text);
    }
    let frame = source
        .raw_frame()
        .expect("a RAW source holds the worker's frame");
    let started = Instant::now();
    let (image, recipe) = match develop_as_shot(frame, decoder.name()) {
        Ok(v) => v,
        Err(e @ DevelopError::Unsupported(_)) => {
            eprintln!("unsupported layout, not developed: {e}");
            return;
        }
        Err(e) => panic!("develop failed: {e}"),
    };
    let ms = started.elapsed().as_millis();
    eprintln!(
        "wb_source={:?} illuminants={:?} cct={:?} weight={} rule={:?} frame={}x{} develop_ms={ms}",
        recipe.wb_source,
        recipe.illuminants,
        recipe.cct_kelvin,
        recipe.matrix_weight,
        recipe.matrix_rule,
        recipe.width,
        recipe.height
    );
    let n = image.pixels().len() as f64;
    let mean: Vec<f64> = (0..3)
        .map(|c| image.pixels().iter().map(|p| f64::from(p[c])).sum::<f64>() / n)
        .collect();
    eprintln!(
        "demosaic={:?} black={:?} white={:?} wb_gains={:?} cam_to_rec709={:?} mean_rgb={mean:.4?}",
        recipe.demosaic,
        recipe.black_levels,
        recipe.white_levels,
        recipe.wb_gains,
        recipe.cam_to_rec709
    );
    let (_, back) = sidecar_round_trip(&recipe);
    assert_eq!(back, recipe);
    let again = develop(frame, &back).unwrap();
    let (a, b) = (bits(&image), bits(&again));
    let differing = a.iter().zip(&b).filter(|(x, y)| x != y).count();
    eprintln!("differing pixels: {differing} of {}", a.len());
    assert_eq!(a, b);
}
