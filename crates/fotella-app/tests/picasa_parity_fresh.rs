//! Fresh edits reach the Picasa-parity kernels without naming a version.
//!
//! An empty stack plus one Shadows edit, made through the gallery's ordinary
//! slider commit and the real sidecar store, is written to a sidecar, read back
//! and rendered. No test line says "version 4": the store decides it.

use std::sync::Arc;

use fotella_app::edits::SidecarEdits;
use fotella_app::thumbs::ThumbLoader;
use fotella_edit::{read_record, render, RenderVersion, Rendered, StackRecord};
use fotella_ui::edit::EditStore;
use fotella_ui::gallery::{self, Entry, Harness};

#[path = "../../fotella-edit/tests/support/picasa_parity.rs"]
mod picasa_parity;

const PICASA_SHADOWS: [f64; 3] = [-33.9, -33.7, -15.6];
const PICASA_COLORTEMP: [f64; 3] = [3.8, -0.3, -8.8];
const PICASA_HIGHLIGHTS: [f64; 3] = [19.1, 18.6, 14.1];
const PICASA_FILL_LIGHT: [f64; 3] = [38.5, 37.8, 21.9];

#[test]
fn a_fresh_shadows_edit_darkens_like_picasa_after_a_sidecar_round_trip() {
    let d = fresh_edit_dmean("shadows", |h| h.set_shadows(0.244211));
    assert!(d.iter().all(|v| *v < 0.0), "shadows must darken: {d:?}");
    picasa_parity::assert_dmean_within(d, PICASA_SHADOWS, 5.0);
}

#[test]
fn a_fresh_highlights_edit_brightens_like_picasa_after_a_sidecar_round_trip() {
    let d = fresh_edit_dmean("highlights", |h| h.set_highlights(0.244211));
    assert!(
        d.iter().all(|v| *v > 10.0),
        "highlights must brighten: {d:?}"
    );
    picasa_parity::assert_dmean_within(d, PICASA_HIGHLIGHTS, 5.0);
}

#[test]
fn a_fresh_fill_light_edit_lifts_like_picasa_after_a_sidecar_round_trip() {
    let d = fresh_edit_dmean("filllight", |h| h.set_fill_light(0.51));
    assert!(d.iter().all(|v| *v > 15.0), "fill light must lift: {d:?}");
    picasa_parity::assert_dmean_within(d, PICASA_FILL_LIGHT, 5.0);
}

#[test]
fn a_fresh_color_temperature_edit_warms_like_picasa_after_a_sidecar_round_trip() {
    let d = fresh_edit_dmean("colortemp", |h| h.set_color_temperature(1.0));
    assert!(d[0] > 0.0 && d[2] < -4.0, "warm shift: {d:?}");
    picasa_parity::assert_dmean_within(d, PICASA_COLORTEMP, 5.0);
}

/// Picasa straighten (5.85 degrees counter-clockwise) on test1.jpg.
const PICASA_STRAIGHTEN: [f64; 3] = [-7.34, -7.81, -8.68];

#[test]
fn a_fresh_straighten_keeps_the_size_fills_the_corners_and_matches_picasa() {
    let (src, (w, h), out) = fresh_edit_render("straighten", |h| h.set_straighten(-5.85));
    assert_eq!((w, h), (256, 192), "the frame keeps its size");
    for (i, (x, y)) in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)]
        .into_iter()
        .enumerate()
    {
        let px = &out[((y * w + x) * 4) as usize..][..4];
        assert_eq!(px[3], 255, "corner {i} is opaque: {px:?}");
        assert!(px[..3] != [0, 0, 0], "corner {i} is not black: {px:?}");
    }
    assert!(out.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
    picasa_parity::assert_dmean_within(picasa_parity::dmean(&src, &out), PICASA_STRAIGHTEN, 5.0);
}

/// Picasa `PicnikTint=1,0.000000,0080cfff` on test1.jpg.
const PICASA_TINT: [f64; 3] = [-43.7, 11.5, 73.6];

#[test]
fn a_fresh_tint_edit_is_a_strong_blue_like_picasa_after_a_sidecar_round_trip() {
    let d = fresh_edit_dmean("tint", |h| h.set_tint([0x80, 0xcf, 0xff], 1.0));
    assert!(d[0] < -20.0, "red must fall: {d:?}");
    assert!(d[2] > 50.0, "blue must rise: {d:?}");
    picasa_parity::assert_dmean_within(d, PICASA_TINT, 5.0);
}

#[test]
fn a_fresh_neutral_balance_renders_picasas_colour_matrix_after_a_sidecar_round_trip() {
    // The gains Auto Color stores for a white estimate of (110, 128, 148). A
    // fresh edit lands in a parity (version 4) record, so the sidecar render
    // is Picasa's matrix, not the Bradford kernel.
    let b = fotella_edit::NeutralBalance {
        l: 1.0887,
        m: 0.9867,
        s: 0.8721,
    };
    let (src, _, out) = fresh_edit_render("balance", |h| h.set_neutral_balance(b));
    let mut want = src.clone();
    fotella_image::neutral_balance_with(&mut want, b, true);
    assert_eq!(out, want);
    let mut bradford = src;
    fotella_image::neutral_balance(&mut bradford, b);
    assert_ne!(out, bradford);
}

/// Picasa `sepia=1` (one click) on test1.jpg.
const PICASA_SEPIA: [f64; 3] = [36.9, 24.2, 29.7];

#[test]
fn a_fresh_sepia_click_lifts_all_channels_like_picasa_after_a_sidecar_round_trip() {
    // Tile 1 is Sepia; the click applies Op::Sepia(1.0) at once.
    let d = fresh_edit_dmean("sepia", |h| h.press_effect(1));
    assert!(d.iter().all(|v| *v > 15.0), "all channels must lift: {d:?}");
    picasa_parity::assert_dmean_within(d, PICASA_SEPIA, 5.0);
}

/// Picasa Retouch (target (926, 414), source (828, 605) of 1024x768) on test1.jpg:
/// the mean change inside the 60 by 60 region around the target.
const PICASA_RETOUCH_REGION: [f64; 3] = [11.2, 6.5, 1.4];

#[test]
fn a_fresh_retouch_writes_version_2_and_lightens_the_target_like_picasa() {
    let (src, (w, _), out) = fresh_edit_render("retouch", |h| {
        h.click_retouch((0.9043, 0.5391), (0.8086, 0.7878));
    });
    let dir = std::env::temp_dir().join(format!(
        "fotella-parity-fresh-retouch-{}",
        std::process::id()
    ));
    let sidecar =
        std::fs::read_to_string(dir.join(".fotella.ini")).expect("the retouch wrote a sidecar");
    assert!(sidecar.contains("retouch=retouch(2;"), "{sidecar}");
    // The region scaled by 1/4 onto the 256 by 192 fixture.
    let (mut d, mut n) = ([0.0f64; 3], 0.0);
    for y in 96..=111usize {
        for x in 224..=239usize {
            let i = (y * w as usize + x) * 4;
            for c in 0..3 {
                d[c] += out[i + c] as f64 - src[i + c] as f64;
            }
            n += 1.0;
        }
    }
    let d = d.map(|v| v / n);
    assert!(
        d.iter().all(|v| *v > 0.0),
        "the target must not darken: {d:?}"
    );
    picasa_parity::assert_dmean_within(d, PICASA_RETOUCH_REGION, 5.0);
}

/// Make one slider edit on a fresh photo through the real store, read the
/// sidecar back, render it, and return the per-channel dmean.
fn fresh_edit_dmean(tag: &str, edit: impl FnOnce(&mut Harness)) -> [f64; 3] {
    let (src, _, out) = fresh_edit_render(tag, edit);
    picasa_parity::dmean(&src, &out)
}

/// The same edit, returning the source, the rendered size and the rendered
/// RGBA8 pixels.
fn fresh_edit_render(tag: &str, edit: impl FnOnce(&mut Harness)) -> (Vec<u8>, (u32, u32), Vec<u8>) {
    let dir =
        std::env::temp_dir().join(format!("fotella-parity-fresh-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    let photo = dir.join("test1.png");
    std::fs::write(&photo, picasa_parity::FIXTURE_PNG).unwrap();

    let governor = fotella_core::PerformanceSettings::default()
        .memory_governor()
        .unwrap();
    let loader = Arc::new(
        ThumbLoader::open_with_governor(&dir.join("thumbs"), gallery::THUMB_EDGE, governor.clone())
            .unwrap(),
    );
    let config = gallery::Config {
        title: String::new(),
        entries: vec![Entry {
            path: photo.clone(),
            caption: String::new(),
        }],
        folders: Vec::new(),
        loader,
        edits: Arc::new(SidecarEdits::with_governor(governor.clone())),
        workers: 1,
        metadata: Arc::new(fotella_ui::metadata::NoMetadata),
        library: None,
        smoke: false,
        root: None,
        edit_script: Vec::new(),
        prefs_path: None,
        performance: gallery::Performance::default(),
        window: None,
        snapshot: None,
        output: None,
        viewer: None,
        display: Some(fotella_ui::display::DisplayConfig {
            governor,
            source: Arc::from(fotella_image::display::platform_source()),
            gpu: Err("the test opens no GPU device".to_string()),
        }),
    };
    let mut harness = Harness::new(config);
    harness.open(0);
    edit(&mut harness);
    harness.flush_render().unwrap();

    let sidecar =
        std::fs::read_to_string(dir.join(".fotella.ini")).expect("the edit wrote a sidecar");
    let record = read_record(&fotella_catalog::LosslessIni::parse(&sidecar), "test1.png").unwrap();
    assert_eq!(record.render_version(), RenderVersion::V4);
    assert!(matches!(record, StackRecord::V1(_)));

    let src = picasa_parity::load_fixture();
    let (size, out) = match render(&record, 256, 192, &src, 1).unwrap() {
        Rendered::Byte {
            width,
            height,
            rgba,
        } => ((width, height), rgba),
        Rendered::Float(img) => ((img.width(), img.height()), img.to_srgb8()),
    };
    (src, size, out)
}

#[test]
fn a_fresh_raw_style_empty_version_3_record_darkens_with_shadows_at_version_5() {
    let dir = std::env::temp_dir().join(format!("fotella-raw-v5-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let photo = dir.join("raw-style.png");
    std::fs::write(&photo, picasa_parity::FIXTURE_PNG).unwrap();
    // The record a RAW photo opens with before this fix: empty version 3.
    let governor = fotella_core::PerformanceSettings::default()
        .memory_governor()
        .unwrap();
    let store = fotella_app::edits::SidecarEdits::with_governor(governor.clone());
    store
        .save_record(
            &photo,
            &StackRecord::V3(fotella_edit::FinalCropStack::default()),
        )
        .unwrap();
    let fresh = fotella_app::edits::SidecarEdits::with_governor(governor);
    let StackRecord::V3(mut stack) = fresh.load_record(&photo).unwrap() else {
        panic!("an empty version 3 record opens as version 3 or 5");
    };
    assert_eq!(stack.render_version(), RenderVersion::V5);
    stack.set(fotella_edit::Op::Shadows(0.244211)).unwrap();
    let src = picasa_parity::load_fixture();
    let out = match render(&StackRecord::V3(stack), 256, 192, &src, 1).unwrap() {
        Rendered::Float(img) => img.to_srgb8(),
        Rendered::Byte { rgba, .. } => rgba,
    };
    let d = picasa_parity::dmean(&src, &out);
    assert!(d.iter().all(|v| *v < 0.0), "shadows must darken: {d:?}");
    picasa_parity::assert_dmean_within(d, PICASA_SHADOWS, 5.0);
    // The old version 3 kernel does not darken like Picasa: the fix matters.
    let mut old = fotella_edit::FinalCropStack::default();
    old.set(fotella_edit::Op::Shadows(0.244211)).unwrap();
    let Rendered::Float(img) = render(&StackRecord::V3(old), 256, 192, &src, 1).unwrap() else {
        panic!("float render");
    };
    let d_old = picasa_parity::dmean(&src, &img.to_srgb8());
    println!("v3 shadows dmean {d_old:?}, v5 {d:?}");
    assert!((d_old[0] - PICASA_SHADOWS[0]).abs() > 5.0, "{d_old:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}
