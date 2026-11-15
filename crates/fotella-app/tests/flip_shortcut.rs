//! Flip Horizontal (Cmd+Shift+H) and Flip Vertical (Cmd+Shift+V) on the Edit
//! screen: the key changes the canvas pixels, adds exactly one undo step and
//! writes `flip=flipped(n)` to the real sidecar.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use fotella_app::edits::SidecarEdits;
use fotella_app::thumbs::ThumbLoader;
use fotella_core::MemoryGovernor;
use fotella_ui::edit::EditStore;
use fotella_ui::gallery::{self, Entry, Harness};

fn governor() -> MemoryGovernor {
    fotella_core::PerformanceSettings::default()
        .memory_governor()
        .expect("default performance settings provide a governor")
}

fn tempdir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fotella-flip-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

/// Every pixel differs, so a mirror cannot pass for the original.
fn photo(dir: &Path) -> PathBuf {
    let path = dir.join("asym.png");
    image::RgbaImage::from_fn(96, 64, |x, y| {
        image::Rgba([
            (x * 2 + 10) as u8,
            (y * 3 + 5) as u8,
            ((x * y) % 251) as u8,
            255,
        ])
    })
    .save_with_format(&path, image::ImageFormat::Png)
    .unwrap();
    path
}

fn config(photo: &Path, edits: Arc<dyn EditStore>) -> gallery::Config {
    let g = governor();
    let work = tempdir("work");
    let loader = Arc::new(
        ThumbLoader::open_with_governor(&work.join("thumbs"), gallery::THUMB_EDGE, g.clone())
            .unwrap(),
    );
    gallery::Config {
        title: String::new(),
        entries: vec![Entry {
            path: photo.to_path_buf(),
            caption: "asym.png".into(),
        }],
        folders: Vec::new(),
        loader,
        edits,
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
            governor: g,
            source: Arc::from(fotella_image::display::platform_source()),
            gpu: Err("the test opens no GPU device".to_string()),
        }),
    }
}

fn sidecar(dir: &Path) -> String {
    std::fs::read_to_string(dir.join(fotella_app::sidecar::FOTELLA_SIDECAR)).unwrap_or_default()
}

fn mirror(w: u32, h: u32, px: &[u8], fh: bool, fv: bool) -> Vec<u8> {
    let mut out = vec![0u8; px.len()];
    for y in 0..h {
        for x in 0..w {
            let (sx, sy) = (
                if fh { w - 1 - x } else { x },
                if fv { h - 1 - y } else { y },
            );
            let (s, d) = (((sy * w + sx) * 4) as usize, ((y * w + x) * 4) as usize);
            out[d..d + 4].copy_from_slice(&px[s..s + 4]);
        }
    }
    out
}

#[test]
fn the_flip_shortcuts_change_the_canvas_and_each_press_is_one_undo_step() {
    let dir = tempdir("photo");
    let photo = photo(&dir);
    let edits = SidecarEdits::with_governor(governor());
    let mut h = Harness::new(config(&photo, Arc::new(edits)));
    h.set_window(1400.0, 1000.0);
    h.open(0);
    h.flush_render().unwrap();
    let (w, ht, before) = h.stage_pixels().unwrap();
    assert!(!sidecar(&dir).contains("flip="));

    h.press_shortcut("h", true);
    h.flush_render().unwrap();
    let (w1, h1, after_h) = h.stage_pixels().unwrap();
    assert_eq!((w1, h1), (w, ht));
    assert_ne!(after_h, before, "the canvas changed");
    assert_eq!(
        after_h,
        mirror(w, ht, &before, true, false),
        "columns mirrored"
    );
    assert!(
        sidecar(&dir).lines().any(|l| l == "flip=flipped(1)"),
        "{}",
        sidecar(&dir)
    );

    h.press_shortcut("v", true);
    h.flush_render().unwrap();
    let (_, _, after_hv) = h.stage_pixels().unwrap();
    assert_eq!(after_hv, mirror(w, ht, &before, true, true));
    assert!(
        sidecar(&dir).lines().any(|l| l == "flip=flipped(3)"),
        "{}",
        sidecar(&dir)
    );

    // Two presses, two undo steps: one undo takes back only the vertical flip.
    h.undo_edit();
    h.flush_render().unwrap();
    assert_eq!(h.stage_pixels().unwrap().2, after_h);
    assert!(sidecar(&dir).lines().any(|l| l == "flip=flipped(1)"));
    h.undo_edit();
    h.flush_render().unwrap();
    assert_eq!(h.stage_pixels().unwrap().2, before);
    assert!(!sidecar(&dir).contains("flip="), "{}", sidecar(&dir));
    // Nothing further to undo: the pixels stay put.
    h.undo_edit();
    h.flush_render().unwrap();
    assert_eq!(h.stage_pixels().unwrap().2, before);

    // The same key again toggles back: H, H leaves no flip.
    h.press_shortcut("h", true);
    h.press_shortcut("h", true);
    h.flush_render().unwrap();
    assert_eq!(h.stage_pixels().unwrap().2, before);
    assert!(!sidecar(&dir).contains("flip="));
}
