//! A click on any of the twenty-one effect tiles (tabs 1 to 5) changes the photo.
//!
//! Each press goes through the gallery's real message on a fresh photo and the
//! real sidecar store. The sidecar is read back and rendered over the in-repo
//! Picasa fixture; no test line names a render version.

use std::sync::Arc;

use fotella_app::edits::SidecarEdits;
use fotella_app::thumbs::ThumbLoader;
use fotella_edit::{read_record, render, Op, OpKind, Rendered, StackRecord};
use fotella_ui::gallery::{self, Entry, Harness};

#[path = "../../fotella-edit/tests/support/picasa_parity.rs"]
mod picasa_parity;

/// The tiles in order, with the op kind a click leaves on the stack.
const TILES: [(&str, OpKind); 36] = [
    ("sharpen", OpKind::Sharpen),
    ("sepia", OpKind::Sepia),
    ("bw", OpKind::Saturation),
    ("warmify", OpKind::Warmify),
    ("filmgrain", OpKind::FilmGrain),
    ("tint", OpKind::Tint),
    ("saturation", OpKind::Saturation),
    ("softfocus", OpKind::SoftFocus),
    ("glow", OpKind::Glow),
    ("filteredbw", OpKind::FilteredBw),
    ("focalbw", OpKind::FocalBw),
    ("graduatedtint", OpKind::GraduatedTint),
    // Picasa tab 4, then tab 5.
    ("invert", OpKind::Invert),
    ("posterize", OpKind::Posterize),
    ("infrared", OpKind::Infrared),
    ("heatmap", OpKind::HeatMap),
    ("duotone", OpKind::DuoTone),
    ("lomo", OpKind::Lomo),
    ("holga", OpKind::Holga),
    ("hdr", OpKind::Hdr),
    ("orton", OpKind::Orton),
    ("sixties", OpKind::Sixties),
    ("crossprocess", OpKind::CrossProcess),
    ("cinemascope", OpKind::Cinemascope),
    ("vignette", OpKind::Vignette),
    ("pixelate", OpKind::Pixelate),
    // The tab 5 frames, which keep the photo's size.
    ("border", OpKind::Border),
    ("polaroid", OpKind::Polaroid),
    ("dropshadow", OpKind::DropShadow),
    ("museummatte", OpKind::MuseumMatte),
    // The tab 5 stylise effects.
    ("pencilsketch", OpKind::PencilSketch),
    ("neon", OpKind::Neon),
    ("comicbook", OpKind::ComicBook),
    // The tab 5 looks.
    ("boost", OpKind::Boost),
    ("soften", OpKind::Soften),
    ("focalzoom", OpKind::FocalZoom),
];

struct Session {
    harness: Harness,
    dir: std::path::PathBuf,
}

fn session(tag: &str) -> Session {
    session_with(tag, None)
}

/// A session whose photo already holds a stored version 1 (no parity) stack.
fn session_with(tag: &str, old: Option<Vec<Op>>) -> Session {
    let dir = std::env::temp_dir().join(format!("fotella-effect-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    let photo = dir.join("test1.png");
    std::fs::write(&photo, picasa_parity::FIXTURE_PNG).unwrap();
    if let Some(ops) = old {
        let stack = fotella_edit::EditStack::from_ops(ops).unwrap();
        let mut ini = fotella_catalog::LosslessIni::parse("");
        fotella_edit::write_record(&mut ini, "test1.png", &StackRecord::V1(stack));
        std::fs::write(dir.join(".fotella.ini"), ini.to_string_lossless()).unwrap();
    }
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
            path: photo,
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
    harness.flush_render().unwrap();
    Session { harness, dir }
}

/// The ops in the sidecar now, and the fixture rendered through them.
fn saved(s: &Session) -> (Vec<Op>, Vec<u8>) {
    let sidecar = std::fs::read_to_string(s.dir.join(".fotella.ini")).expect("a sidecar");
    let record = read_record(&fotella_catalog::LosslessIni::parse(&sidecar), "test1.png").unwrap();
    let src = picasa_parity::load_fixture();
    let out = match render(&record, 256, 192, &src, 1).unwrap() {
        Rendered::Byte { rgba, .. } => rgba,
        Rendered::Float(img) => img.to_srgb8(),
    };
    let ops = match &record {
        StackRecord::V1(s) => s.ops(),
        StackRecord::V2(f) => f.ops(),
        StackRecord::V3(f) => f.ops(),
    };
    (ops, out)
}

#[test]
fn one_click_on_each_effect_tile_changes_the_photo_with_one_op() {
    let src = picasa_parity::load_fixture();
    for (i, (name, kind)) in TILES.iter().enumerate() {
        let mut s = session(name);
        s.harness.press_effect(i);
        s.harness.flush_render().unwrap();
        let (ops, out) = saved(&s);
        assert_eq!(ops.len(), 1, "{name}: ops on the stack, got {ops:?}");
        assert!(ops.iter().any(|op| op.kind() == *kind), "{name}: {ops:?}");
        let mad = picasa_parity::mad(&src, &out);
        assert!(
            mad > 0.5,
            "{name}: MAD {mad:.3} against the unedited render"
        );
        println!("{name}: MAD {mad:.2}");
    }
}

#[test]
fn a_click_then_a_slider_move_leaves_one_op_with_the_sliders_value() {
    // Glow (8), Sharpen (0) and Tint (5): the slider refines the committed op.
    for (i, v) in [(8usize, 0.3f32), (0, 1.0), (5, 0.4)] {
        let (name, kind) = TILES[i];
        let mut s = session(&format!("slide-{name}"));
        s.harness.press_effect(i);
        s.harness.set_slider(kind, v);
        s.harness.flush_render().unwrap();
        let (ops, _) = saved(&s);
        assert_eq!(ops.len(), 1, "{name}: {ops:?}");
        assert_eq!(ops[0].kind(), kind);
        let got = match &ops[0] {
            Op::Glow(g) => g.intensity(),
            Op::Sharpen(x) => *x,
            Op::Tint(t) => t.amount(),
            other => panic!("{other:?}"),
        };
        assert!((got - v).abs() < 1e-6, "{name}: {got} vs {v}");
    }
}

#[test]
fn a_second_press_on_an_open_tile_closes_it_without_a_second_op() {
    let mut s = session("toggle");
    s.harness.press_effect(8);
    s.harness.press_effect(8);
    s.harness.flush_render().unwrap();
    let (ops, _) = saved(&s);
    assert_eq!(ops.len(), 1, "{ops:?}");
}

#[test]
fn the_edit_script_effect_step_applies_the_same_preset_as_a_click() {
    let a = {
        let mut s = session("script-a");
        s.harness.press_effect(8);
        s.harness.flush_render().unwrap();
        saved(&s)
    };
    let b = {
        let mut s = session("script-b");
        let steps = fotella_ui::edit::EditStep::parse_script("effect=glow").unwrap();
        for step in steps {
            s.harness.script_step(step);
        }
        s.harness.flush_render().unwrap();
        saved(&s)
    };
    assert_eq!(a.0, b.0);
    assert_eq!(a.1, b.1);
}

/// Picasa `warm=1` on test1.jpg: mean change per channel.
const PICASA_WARMIFY: [f64; 3] = [6.9, -7.6, -10.1];

#[test]
fn warmify_click_matches_picasa() {
    let warmify = TILES.iter().position(|(n, _)| *n == "warmify").unwrap();
    let mut s = session("warmify-picasa");
    s.harness.press_effect(warmify);
    s.harness.flush_render().unwrap();
    // The sidecar round trip: read back from disk, render with no version named.
    let sidecar = std::fs::read_to_string(s.dir.join(".fotella.ini")).expect("a sidecar");
    let record = read_record(&fotella_catalog::LosslessIni::parse(&sidecar), "test1.png").unwrap();
    assert_eq!(
        record.render_version(),
        fotella_edit::RenderVersion::V4,
        "a fresh edit starts on the parity version"
    );
    let (ops, out) = saved(&s);
    let src = picasa_parity::load_fixture();
    let d = picasa_parity::dmean(&src, &out);
    assert_eq!(ops, vec![Op::Warmify(1.0)], "one op on the stack");
    println!("warmify: {ops:?} dmean {d:?}");
    picasa_parity::assert_dmean_within(d, PICASA_WARMIFY, 5.0);
    // The tile is one undo step.
    s.harness.undo_edit();
    s.harness.flush_render().unwrap();
    let sidecar = std::fs::read_to_string(s.dir.join(".fotella.ini")).unwrap_or_default();
    let left = read_record(&fotella_catalog::LosslessIni::parse(&sidecar), "test1.png")
        .map(|r| match r {
            StackRecord::V1(s) => s.ops(),
            StackRecord::V2(f) => f.ops(),
            StackRecord::V3(f) => f.ops(),
        })
        .unwrap_or_default();
    assert!(
        left.is_empty(),
        "one undo takes all of Warmify off: {left:?}"
    );
}

#[test]
fn a_warmify_sidecar_from_the_old_tile_renders_unchanged() {
    // The old tile stored WhiteBalance(40); the op is held by value.
    let src = picasa_parity::load_fixture();
    let stack = fotella_edit::EditStack::from_ops([Op::WhiteBalance(40.0)]).unwrap();
    let ini = {
        let mut ini = fotella_catalog::LosslessIni::parse("");
        fotella_edit::write_record(&mut ini, "old.png", &StackRecord::V1(stack.clone()));
        ini.to_string_lossless()
    };
    let back = read_record(&fotella_catalog::LosslessIni::parse(&ini), "old.png").unwrap();
    let StackRecord::V1(back) = &back else {
        panic!("{back:?}")
    };
    assert_eq!(back.ops(), vec![Op::WhiteBalance(40.0)]);
    let (_, _, want) = fotella_edit::apply(&stack, 256, 192, &src, 1);
    let (_, _, got) = fotella_edit::apply(back, 256, 192, &src, 1);
    assert_eq!(got, want);
    assert_ne!(got, src);
}

#[test]
fn every_tile_preview_equals_the_pixels_after_the_click_on_a_fresh_photo() {
    let src = picasa_parity::load_fixture();
    for (i, (name, _)) in TILES.iter().enumerate() {
        let mut s = session(&format!("parity-{name}"));
        let preview = s
            .harness
            .effect_tile_preview(i, 256, 192, &src)
            .unwrap_or_else(|| panic!("{name}: no preview"));
        s.harness.press_effect(i);
        s.harness.flush_render().unwrap();
        let (w, h, stage) = s.harness.stage_pixels().expect("a stage");
        assert_eq!((w, h), (256, 192), "{name}");
        let (_, saved) = saved(&s);
        assert_eq!(preview, stage, "{name}: preview differs from the click");
        // Film grain is seeded from the photo id, which the saved render here
        // does not know; every other tile is pixel-exact against the file.
        if *name != "filmgrain" {
            assert_eq!(
                preview, saved,
                "{name}: preview differs from the saved render"
            );
        }
    }
}

#[test]
fn a_sepia_preview_is_the_parity_kernel_not_the_old_one() {
    let src = picasa_parity::load_fixture();
    let s = session("sepia-kernel");
    let sepia = TILES.iter().position(|(n, _)| *n == "sepia").unwrap();
    let preview = s
        .harness
        .effect_tile_preview(sepia, 256, 192, &src)
        .unwrap();
    let old = fotella_edit::apply(
        &fotella_edit::EditStack::from_ops([Op::Sepia(1.0)]).unwrap(),
        256,
        192,
        &src,
        1,
    )
    .2;
    assert!(
        picasa_parity::mad(&preview, &old) > 5.0,
        "preview still uses the old kernel"
    );
}

#[test]
fn an_old_version_1_photo_previews_and_clicks_with_the_old_kernels() {
    let src = picasa_parity::load_fixture();
    let stored = Op::Exposure(0.1);
    for (i, (name, _)) in TILES.iter().enumerate() {
        let mut s = session_with(&format!("old-{name}"), Some(vec![stored.clone()]));
        let preview = s.harness.effect_tile_preview(i, 256, 192, &src).unwrap();
        s.harness.press_effect(i);
        s.harness.flush_render().unwrap();
        let (ops, _) = saved(&s);
        let click_op = ops
            .iter()
            .find(|o| **o != stored)
            .expect("the tile op")
            .clone();
        let record = s.harness.saved_record().unwrap();
        let StackRecord::V1(stack) = &record else {
            panic!("{name}: {record:?}")
        };
        assert!(
            !stack.parity(),
            "{name}: an old record must stay on the old kernels"
        );
        // The tile alone on a plain stack is the old render of the click op.
        let alone = fotella_edit::EditStack::from_ops([click_op.clone()]).unwrap();
        let id = s.harness.source_id().unwrap();
        let want = fotella_edit::apply(&alone, 256, 192, &src, id).2;
        assert_eq!(preview, want, "{name}: preview is not the V1 render");
        // The click is the same op with the same old kernels on top of the stored op.
        let both = fotella_edit::EditStack::from_ops([stored.clone(), click_op]).unwrap();
        let (_, _, stage) = s.harness.stage_pixels().unwrap();
        let want = fotella_edit::apply(&both, 256, 192, &src, id).2;
        assert_eq!(stage, want, "{name}: the click is not the V1 render");
    }
}
