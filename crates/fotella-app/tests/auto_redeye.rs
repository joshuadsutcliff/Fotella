//! Auto Red Eye (extension E6) through the real Edit screen: one undoable
//! edit when eyes are found, no edit and no sidecar change when none are.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use fotella_app::edits::SidecarEdits;
use fotella_app::thumbs::ThumbLoader;
use fotella_core::MemoryGovernor;
use fotella_ui::gallery::{self, Entry, Harness};

const W: u32 = 640;
const H: u32 = 480;
const DISCS: [(f32, f32); 2] = [(160.0, 200.0), (480.0, 210.0)];

fn governor() -> MemoryGovernor {
    fotella_core::PerformanceSettings::default()
        .memory_governor()
        .expect("default performance settings provide a governor")
}

fn tempdir(name: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("fotella-e6-{name}-{n}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

/// A skin-coloured frame, with red discs of radius 6 when `eyes` is set.
fn photo(dir: &Path, eyes: bool) -> PathBuf {
    let img = image::RgbaImage::from_fn(W, H, |x, y| {
        let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
        let eye = eyes && DISCS.iter().any(|(cx, cy)| (px - cx).hypot(py - cy) <= 6.0);
        if eye {
            image::Rgba([200, 30, 30, 255])
        } else {
            image::Rgba([220, 170, 140, 255])
        }
    });
    let path = dir.join("gradient.png");
    img.save_with_format(&path, image::ImageFormat::Png)
        .unwrap();
    path
}

fn open(photo: &Path) -> Harness {
    let work = tempdir("work");
    let governor = governor();
    let loader = Arc::new(
        ThumbLoader::open_with_governor(
            &work.join("thumbs"),
            gallery::THUMB_EDGE,
            governor.clone(),
        )
        .unwrap(),
    );
    let config = gallery::Config {
        title: String::new(),
        entries: vec![Entry {
            path: photo.to_path_buf(),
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
    harness
}

fn sidecar(dir: &Path) -> Option<Vec<u8>> {
    std::fs::read(dir.join(fotella_app::sidecar::FOTELLA_SIDECAR)).ok()
}

#[test]
fn auto_red_eye_on_two_discs_is_one_undo_step_and_changes_the_canvas() {
    let dir = tempdir("eyes");
    let path = photo(&dir, true);
    let mut harness = open(&path);
    let (_, _, before) = harness.stage_pixels().unwrap();
    let steps_before = sidecar(&dir)
        .map(|b| String::from_utf8_lossy(&b).matches("redeye").count())
        .unwrap_or(0);

    harness.auto_red_eye();
    harness.flush_render().unwrap();
    let (_, _, after) = harness.stage_pixels().unwrap();
    assert_ne!(before, after, "the canvas did not change");
    let text = String::from_utf8(sidecar(&dir).expect("the edit was saved")).unwrap();
    assert!(text.contains("redeye="), "{text}");
    assert!(text.matches("redeye").count() > steps_before);
    // The two discs lose their red; the canvas elsewhere is the same.
    let at = |buf: &[u8], x: usize, y: usize| {
        let i = (y * W as usize + x) * 4;
        [buf[i], buf[i + 1], buf[i + 2]]
    };
    for (cx, cy) in DISCS {
        let p = at(&after, cx as usize, cy as usize);
        assert!(p[0] < 2 * p[1].max(p[2]), "{p:?} is still red");
        assert!(at(&before, cx as usize, cy as usize)[0] > 150);
    }
    assert_eq!(at(&before, 5, 5), at(&after, 5, 5));

    // One undo removes both regions at once.
    harness.undo_edit();
    harness.flush_render().unwrap();
    let (_, _, undone) = harness.stage_pixels().unwrap();
    assert_eq!(undone, before, "one undo restores the original canvas");
    // Pressing again after the undo works as a fresh single edit.
    harness.auto_red_eye();
    harness.flush_render().unwrap();
    assert_eq!(harness.stage_pixels().unwrap().2, after);
    // A second press finds the eyes already covered and adds nothing.
    harness.auto_red_eye();
    assert_eq!(harness.status(), "No red eyes found");
    harness.flush_render().unwrap();
    assert_eq!(harness.stage_pixels().unwrap().2, after);
}

#[test]
fn auto_red_eye_on_a_red_free_photo_says_so_and_writes_nothing() {
    let dir = tempdir("none");
    let path = photo(&dir, false);
    let mut harness = open(&path);
    let before = sidecar(&dir);
    let (_, _, canvas) = harness.stage_pixels().unwrap();

    harness.auto_red_eye();
    harness.flush_render().unwrap();

    assert_eq!(harness.status(), "No red eyes found");
    assert_eq!(sidecar(&dir), before, "the sidecar changed");
    assert_eq!(harness.stage_pixels().unwrap().2, canvas);
}
