//! Picture > Batch Edit (extension E8) through the real gallery messages, the
//! real sidecar store and real photo files: every selected photo gets the
//! single-photo edit in its own sidecar.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use fotella_app::edits::SidecarEdits;
use fotella_app::thumbs::ThumbLoader;
use fotella_edit::{Op, OpKind};
use fotella_ui::edit::EditStore;
use fotella_ui::gallery::{self, Entry, Harness};

const W: u32 = 200;
const H: u32 = 150;

fn governor() -> fotella_core::MemoryGovernor {
    fotella_core::PerformanceSettings::default()
        .memory_governor()
        .expect("default performance settings provide a governor")
}

fn tempdir(name: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("fotella-e8-{name}-{n}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

/// A non-flat photo; `seed` makes each one different.
fn pixels(seed: u32) -> image::RgbaImage {
    image::RgbaImage::from_fn(W, H, |x, y| {
        image::Rgba([
            (60 + (x * (3 + seed)) % 140) as u8,
            (40 + (y * (2 + seed)) % 120) as u8,
            (30 + ((x + y) * (1 + seed)) % 100) as u8,
            255,
        ])
    })
}

fn save_png(img: &image::RgbaImage, path: &Path) {
    img.save_with_format(path, image::ImageFormat::Png).unwrap();
}

/// A skin-coloured frame, with red discs when `eyes` is set.
fn eyes_photo(eyes: bool) -> image::RgbaImage {
    const DISCS: [(f32, f32); 2] = [(50.0, 60.0), (130.0, 62.0)];
    image::RgbaImage::from_fn(640, 480, |x, y| {
        let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
        let on = |(cx, cy): &(f32, f32)| (px - cx * 3.2).hypot(py - cy * 3.2) <= 6.0;
        if eyes && DISCS.iter().any(on) {
            image::Rgba([200, 30, 30, 255])
        } else {
            image::Rgba([220, 170, 140, 255])
        }
    })
}

struct Lib {
    harness: Harness,
    edits: Arc<SidecarEdits>,
    photos: Vec<PathBuf>,
    dir: PathBuf,
}

fn library(images: &[image::RgbaImage]) -> Lib {
    let dir = tempdir("lib");
    let photos: Vec<PathBuf> = images
        .iter()
        .enumerate()
        .map(|(i, img)| {
            let p = dir.join(format!("p{i}.png"));
            save_png(img, &p);
            p
        })
        .collect();
    let g = governor();
    let loader = Arc::new(
        ThumbLoader::open_with_governor(&dir.join("thumbs"), gallery::THUMB_EDGE, g.clone())
            .unwrap(),
    );
    let edits = Arc::new(SidecarEdits::with_governor(g.clone()));
    let config = gallery::Config {
        title: String::new(),
        entries: photos
            .iter()
            .map(|p| Entry {
                path: p.clone(),
                caption: String::new(),
            })
            .collect(),
        folders: Vec::new(),
        loader,
        edits: edits.clone(),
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
    };
    Lib {
        harness: Harness::new(config),
        edits,
        photos,
        dir,
    }
}

impl Lib {
    fn select_all(&mut self) {
        self.harness.select(0);
        self.harness.select_range_to(self.photos.len() - 1);
    }

    fn ops(&self, i: usize) -> Vec<Op> {
        self.edits.load(&self.photos[i]).unwrap().ops()
    }

    fn steps(&self, i: usize) -> bool {
        !self.edits.load(&self.photos[i]).unwrap().journal_is_empty()
    }

    /// Photo `i` as the Edit screen renders it, from a fresh open.
    fn stage(&mut self, i: usize) -> (u32, u32, Vec<u8>) {
        self.harness.open(i);
        self.harness.flush_render().unwrap();
        let s = self.harness.stage_pixels().unwrap();
        self.harness.back_to_library();
        s
    }

    fn sidecar(&self) -> String {
        std::fs::read_to_string(self.dir.join(fotella_app::sidecar::FOTELLA_SIDECAR))
            .unwrap_or_default()
    }
}

/// The photo `img` alone in a library, after one click on effect tile `tile`.
fn single_click(img: &image::RgbaImage, tile: usize) -> (u32, u32, Vec<u8>) {
    let mut lib = library(std::slice::from_ref(img));
    lib.harness.open(0);
    lib.harness.flush_render().unwrap();
    lib.harness.press_effect(tile);
    lib.harness.flush_render().unwrap();
    lib.harness.stage_pixels().unwrap()
}

#[test]
fn batch_sepia_writes_each_sidecar_and_matches_the_single_click_render() {
    let images = [pixels(0), pixels(1), pixels(2)];
    let mut lib = library(&images);
    lib.select_all();
    assert_eq!(
        lib.harness.batch_item("Sepia").map(|(on, _)| on),
        Some(true)
    );
    lib.harness.batch_press("Sepia");
    assert!(
        lib.harness
            .library_status()
            .contains("Sepia: changed 3 of 3 photos"),
        "{}",
        lib.harness.library_status()
    );
    for i in 0..3 {
        assert_eq!(lib.ops(i), vec![Op::Sepia(1.0)], "photo {i}");
        assert!(lib.steps(i), "photo {i} has an undo step");
    }
    // Sepia is tile 1. Each batch render equals the single click's, and the
    // photo really changed.
    for (i, img) in images.iter().enumerate() {
        let batch = lib.stage(i);
        let single = single_click(img, 1);
        assert_eq!((batch.0, batch.1), (single.0, single.1));
        assert_eq!(
            batch.2, single.2,
            "photo {i}: batch render differs from the click"
        );
        let plain = library(std::slice::from_ref(img)).stage(0);
        assert_ne!(batch.2, plain.2, "photo {i} did not change");
    }
}

#[test]
fn batch_rotate_clockwise_swaps_each_photos_dimensions() {
    let mut lib = library(&[pixels(0), pixels(1), pixels(2)]);
    lib.select_all();
    lib.harness.batch_press("Rotate Clockwise");
    for i in 0..3 {
        let (w, h, _) = lib.stage(i);
        assert_eq!((w, h), (H, W), "photo {i}");
        assert_eq!(lib.ops(i).len(), 1);
        assert_eq!(lib.ops(i)[0].kind(), OpKind::Rotate);
    }
    lib.harness.batch_press("Rotate Counter-Clockwise");
    for i in 0..3 {
        assert_eq!(lib.stage(i).0, W, "photo {i} is back");
    }
}

#[test]
fn batch_auto_red_eye_changes_only_the_photo_with_eyes() {
    let mut lib = library(&[eyes_photo(true), eyes_photo(false)]);
    lib.select_all();
    let before_none = lib.edits.load(&lib.photos[1]).unwrap();
    lib.harness.batch_press("Auto Red Eye");
    assert!(
        lib.ops(0).iter().any(|o| o.kind() == OpKind::RedEye),
        "{:?}",
        lib.ops(0)
    );
    assert!(lib.ops(1).is_empty(), "{:?}", lib.ops(1));
    assert!(!lib.steps(1));
    assert_eq!(lib.edits.load(&lib.photos[1]).unwrap(), before_none);
    assert!(
        lib.harness
            .library_status()
            .contains("changed 1 of 2 photos"),
        "{}",
        lib.harness.library_status()
    );
    // The discs lost their red in the first photo only.
    let (w, _, px) = lib.stage(0);
    let at = ((60.0 * 3.2) as usize * w as usize + (50.0 * 3.2) as usize) * 4;
    assert!(
        px[at] < 2 * px[at + 1].max(px[at + 2]),
        "{:?} is still red",
        &px[at..at + 3]
    );
}

#[test]
fn undo_all_edits_asks_first_and_cancel_changes_nothing() {
    let mut lib = library(&[pixels(0), pixels(1), pixels(2)]);
    lib.select_all();
    lib.harness.batch_press("Sepia");
    lib.harness.batch_press("Rotate Clockwise");
    let before = lib.sidecar();
    assert_eq!(before.matches("\nsepia=1").count(), 3, "{before}");

    lib.harness.batch_press("Undo All Edits...");
    assert!(lib.harness.batch_confirm_open(), "the dialog did not open");
    assert_eq!(lib.sidecar(), before, "asking changed a file");
    lib.harness.batch_confirm(false);
    assert!(!lib.harness.batch_confirm_open());
    assert_eq!(lib.sidecar(), before, "cancel changed a file");
    for i in 0..3 {
        assert_eq!(lib.ops(i).len(), 2);
    }

    lib.harness.batch_press("Undo All Edits...");
    lib.harness.batch_confirm(true);
    for i in 0..3 {
        assert!(lib.ops(i).is_empty(), "photo {i}: {:?}", lib.ops(i));
    }
    let after = lib.sidecar();
    assert!(
        !after.contains("sepia") && !after.contains("rotate"),
        "{after}"
    );
    // The photos render as the originals again.
    let plain = library(&[pixels(0)]).stage(0);
    assert_eq!(lib.stage(0).2, plain.2);
    assert_eq!(
        gallery::UNDO_ALL_QUESTION,
        "This will remove all edits you have made to ALL of the selected pictures."
    );
}

#[test]
fn undo_after_a_batch_is_one_step_per_photo_and_restores_its_pixels() {
    let images = [pixels(0), pixels(1), pixels(2)];
    let mut lib = library(&images);
    let originals: Vec<_> = (0..3).map(|i| lib.stage(i)).collect();
    lib.select_all();
    lib.harness.batch_press("Sepia");
    // Undo is per photo: select photo 1 alone and undo.
    lib.harness.select(1);
    lib.harness.undo_edit();
    assert!(lib.ops(1).is_empty(), "{:?}", lib.ops(1));
    assert_eq!(lib.ops(0), vec![Op::Sepia(1.0)]);
    assert_eq!(lib.ops(2), vec![Op::Sepia(1.0)]);
    assert_eq!(lib.stage(1), originals[1], "photo 1 is its original again");
    assert_ne!(lib.stage(0).2, originals[0].2);
    // Redo brings it back.
    lib.harness.select(1);
    lib.harness.redo_edit();
    assert_eq!(lib.ops(1), vec![Op::Sepia(1.0)]);
}

#[test]
fn the_menu_is_off_with_no_photo_selected_and_on_with_one() {
    let mut lib = library(&[pixels(0), pixels(1)]);
    // Nothing is selected yet.
    let (on, why) = lib.harness.menu_item("Batch Edit").unwrap();
    assert!(!on, "Batch Edit is on with nothing selected");
    assert!(!why.is_empty());
    assert!(lib.harness.batch_item("Sepia").is_some_and(|(on, _)| !on));
    lib.harness.batch_press("Sepia");
    assert!(lib.ops(0).is_empty() && lib.ops(1).is_empty());

    lib.harness.select(0);
    assert!(lib.harness.menu_item("Batch Edit").unwrap().0);
    assert!(lib.harness.batch_item("Sepia").unwrap().0);
    // Text visibility does not exist in fotella, so those two stay off.
    assert!(!lib.harness.batch_item("Show Text").unwrap().0);
    assert!(!lib.harness.batch_item("Hide Text").unwrap().0);
    lib.harness.batch_press("Sepia");
    assert_eq!(lib.ops(0), vec![Op::Sepia(1.0)]);
    assert!(lib.ops(1).is_empty());
}
