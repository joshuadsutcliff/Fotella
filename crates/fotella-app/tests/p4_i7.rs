//! The P4-I7 gate: the slideshow and single view, driven through the messages
//! the menus, keys and buttons send, over a real sidecar store and loader.
//! `slideshow_tick` is the path the Frame handler takes, with hand-driven
//! durations. No test opens a window, so drawing is not proved here.
//!
//! The motion tests change the process's reduced-motion setting, so every
//! test takes `LOCK` and `Restore` puts Auto back, even after a failure.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use fotella_app::edits::SidecarEdits;
use fotella_app::thumbs::ThumbLoader;
use fotella_core::{MemoryGovernor, MotionChoice};
use fotella_ui::gallery::{self, CompareMode, Entry, Folder, Harness};
use fotella_ui::theme;
use iced::keyboard::key::Named;

static LOCK: Mutex<()> = Mutex::new(());

struct Restore(#[allow(dead_code)] MutexGuard<'static, ()>);

impl Drop for Restore {
    fn drop(&mut self) {
        theme::set_motion(MotionChoice::Auto);
    }
}

/// Hold the process-global motion setting, with reduced motion off so a test
/// that does not care is not at the mercy of the OS setting.
fn exclusive() -> Restore {
    let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    theme::set_motion(MotionChoice::Off);
    Restore(guard)
}

fn governor() -> MemoryGovernor {
    fotella_core::PerformanceSettings::default()
        .memory_governor()
        .expect("default performance settings provide a governor")
}

fn tempdir(name: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("fotella-p4-i7-{name}-{n}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

/// A real PNG of `w` by `h`, shaded so an edit changes its pixels.
fn png(dir: &Path, name: &str, w: u32, h: u32) -> PathBuf {
    let path = dir.join(name);
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            rgba.extend_from_slice(&[(x % 200) as u8 + 20, (y % 200) as u8 + 20, 90, 255]);
        }
    }
    image::save_buffer(&path, &rgba, w, h, image::ColorType::Rgba8).unwrap();
    path
}

fn pngs(dir: &Path, n: usize) -> Vec<PathBuf> {
    (0..n)
        .map(|i| png(dir, &format!("p{i}.png"), 60, 40))
        .collect()
}

fn config(photos: &[PathBuf], folders: Vec<Folder>) -> gallery::Config {
    let g = governor();
    let work = tempdir("work");
    let loader = Arc::new(
        ThumbLoader::open_with_governor(&work.join("thumbs"), gallery::THUMB_EDGE, g.clone())
            .unwrap(),
    );
    gallery::Config {
        title: String::new(),
        entries: photos
            .iter()
            .map(|p| Entry {
                path: p.clone(),
                caption: String::new(),
            })
            .collect(),
        folders,
        loader,
        edits: Arc::new(SidecarEdits::with_governor(g.clone())),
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

/// A gallery over `photos`, the first `split` in folder A and the rest in B.
fn two_folders(photos: &[PathBuf], split: usize) -> Harness {
    let folder = |name: &str, range| Folder {
        name: name.into(),
        path: PathBuf::from(name),
        date: None,
        range,
    };
    Harness::new(config(
        photos,
        vec![folder("A", 0..split), folder("B", split..photos.len())],
    ))
}

fn show(photos: &[PathBuf]) -> Harness {
    let mut h = Harness::new(config(photos, Vec::new()));
    h.menu_press("Slideshow");
    h
}

#[test]
fn the_slideshow_transition_follows_reduced_motion() {
    let _x = exclusive();
    let dir = tempdir("motion");
    let photos = pngs(&dir, 4);
    let mut h = show(&photos);
    let dwell = h.slideshow_dwell().unwrap();
    assert_eq!(dwell, Duration::from_secs(3));

    // Reduced motion on: the next slide lands at once.
    theme::set_motion(MotionChoice::On);
    let before = h.slideshow_path().unwrap();
    h.slideshow_tick(dwell);
    assert_ne!(h.slideshow_path().unwrap(), before, "the slide changed");
    assert_eq!(h.transition_remaining(), Duration::ZERO);
    assert_eq!(h.slide_opacity(), 1.0);
    assert_eq!(h.slideshow_dwell().unwrap(), dwell, "dwell does not follow");

    // Off, mid-show: the next slide fades, with no restart.
    theme::set_motion(MotionChoice::Off);
    let before = h.slideshow_path().unwrap();
    h.slideshow_tick(dwell);
    assert_ne!(h.slideshow_path().unwrap(), before, "the slide changed");
    let left = h.transition_remaining();
    assert!(left > Duration::ZERO);
    assert_eq!(h.slide_opacity(), 0.0, "the fade starts at the old slide");
    assert_eq!(h.slideshow_dwell().unwrap(), dwell, "dwell does not follow");

    // A further partial tick moves the same fade; there is no second clock.
    h.slideshow_tick(left / 2);
    assert!(h.transition_remaining() < left);
    assert!(h.slide_opacity() > 0.0 && h.slide_opacity() < 1.0);

    // Back on mid-fade: the running fade finishes, the next slide is instant.
    theme::set_motion(MotionChoice::On);
    h.slideshow_tick(dwell);
    assert_eq!(h.transition_remaining(), Duration::ZERO);
    assert_eq!(h.slide_opacity(), 1.0);
}

#[test]
fn only_the_dwell_advances_and_pause_stops_it() {
    let _x = exclusive();
    let dir = tempdir("dwell");
    let photos = pngs(&dir, 3);
    let mut h = show(&photos);
    assert_eq!(h.slideshow_path(), Some(photos[0].clone()));
    h.slideshow_tick(Duration::from_millis(2999));
    assert_eq!(
        h.slideshow_path(),
        Some(photos[0].clone()),
        "below the dwell"
    );
    h.slideshow_tick(Duration::from_millis(1));
    assert_eq!(h.slideshow_path(), Some(photos[1].clone()), "at the dwell");

    h.key(Named::Space);
    assert_eq!(h.slideshow_paused(), Some(true));
    h.slideshow_tick(Duration::from_secs(60));
    assert_eq!(h.slideshow_path(), Some(photos[1].clone()), "paused");
    h.key(Named::Space);
    assert_eq!(h.slideshow_paused(), Some(false));
    h.slideshow_tick(Duration::from_secs(3));
    assert_eq!(h.slideshow_path(), Some(photos[2].clone()), "resumed");

    // Past the last photo it wraps.
    h.slideshow_tick(Duration::from_secs(3));
    assert_eq!(h.slideshow_path(), Some(photos[0].clone()), "wrapped");
    // A long gap between frames advances one slide, not several.
    h.slideshow_tick(Duration::from_secs(60));
    assert_eq!(h.slideshow_path(), Some(photos[1].clone()));
}

/// E16: Loop on (the default) wraps from the last photo to the first. Off,
/// the dwell on the last photo ends the show, and a step key stops at the
/// end. The L key flips it, and the choice is the remembered one.
#[test]
fn loop_wraps_and_no_loop_ends_at_the_last_photo() {
    let _x = exclusive();
    let dir = tempdir("loop");
    let photos = pngs(&dir, 3);
    let mut h = show(&photos);
    assert!(h.slideshow_loop(), "looping is the default");
    h.slideshow_tick(Duration::from_secs(3));
    h.slideshow_tick(Duration::from_secs(3));
    assert_eq!(h.slideshow_path(), Some(photos[2].clone()));
    h.slideshow_tick(Duration::from_secs(3));
    assert_eq!(
        h.slideshow_path(),
        Some(photos[0].clone()),
        "wrapped to the first"
    );

    // L turns Loop off in the running show; at the last photo it stops.
    h.key_char("l");
    assert!(!h.slideshow_loop());
    h.key(Named::ArrowLeft);
    h.slideshow_settle();
    assert_eq!(h.slideshow_path(), Some(photos[0].clone()), "no wrap back");
    h.key(Named::ArrowRight);
    h.slideshow_settle();
    h.key(Named::ArrowRight);
    h.slideshow_settle();
    assert_eq!(h.slideshow_path(), Some(photos[2].clone()));
    h.key(Named::ArrowRight);
    h.slideshow_settle();
    assert_eq!(
        h.slideshow_path(),
        Some(photos[2].clone()),
        "no wrap forward"
    );
    assert!(h.slideshow_active());
    h.slideshow_tick(Duration::from_secs(3));
    assert!(
        !h.slideshow_active(),
        "the dwell on the last photo ended the show"
    );

    // A new show starts with the remembered choice, and On wraps again.
    h.menu_press("Slideshow");
    assert!(h.slideshow_active());
    h.set_slideshow_loop(true);
    h.key(Named::ArrowLeft);
    h.slideshow_settle();
    assert_eq!(
        h.slideshow_path(),
        Some(photos[2].clone()),
        "left wraps with Loop on"
    );
}

#[test]
fn the_real_frame_path_runs_the_same_advance_without_jumping() {
    let _x = exclusive();
    let dir = tempdir("frame");
    let photos = pngs(&dir, 2);
    let mut h = show(&photos);
    assert!(h.slideshow_wants_frames(), "a playing show asks for frames");
    h.frame();
    assert_eq!(h.slideshow_path(), Some(photos[0].clone()));
    assert!(h.slideshow_elapsed().unwrap() < Duration::from_secs(3));
    h.key(Named::Space);
    h.slideshow_settle();
    h.slideshow_tick(Duration::from_secs(1));
    assert!(!h.slideshow_wants_frames(), "a settled pause asks for none");
}

#[test]
fn step_keys_move_and_wrap_and_dwell_keys_stay_in_bounds() {
    let _x = exclusive();
    let dir = tempdir("keys");
    let photos = pngs(&dir, 3);
    let mut h = show(&photos);
    h.key(Named::ArrowRight);
    h.slideshow_settle();
    assert_eq!(h.slideshow_path(), Some(photos[1].clone()));
    h.key(Named::ArrowLeft);
    h.slideshow_settle();
    h.key(Named::ArrowLeft);
    h.slideshow_settle();
    assert_eq!(h.slideshow_path(), Some(photos[2].clone()), "left wraps");

    h.key(Named::ArrowUp);
    assert_eq!(h.slideshow_dwell(), Some(Duration::from_secs(4)));
    h.key(Named::ArrowDown);
    assert_eq!(h.slideshow_dwell(), Some(Duration::from_secs(3)));
    for _ in 0..40 {
        h.key(Named::ArrowUp);
    }
    assert_eq!(h.slideshow_dwell(), Some(Duration::from_secs(30)));
    for _ in 0..40 {
        h.key(Named::ArrowDown);
    }
    assert_eq!(h.slideshow_dwell(), Some(Duration::from_secs(1)));
    let at = h.slideshow_path();
    h.slideshow_tick(Duration::from_millis(999));
    assert_eq!(h.slideshow_path(), at, "the new dwell governs");
    h.slideshow_tick(Duration::from_millis(1));
    assert_ne!(h.slideshow_path(), at);
}

#[test]
fn exit_restores_screen_selection_and_scroll() {
    let _x = exclusive();
    let dir = tempdir("exit");
    let photos = pngs(&dir, 4);
    let mut h = Harness::new(config(&photos, Vec::new()));
    h.set_visible(800.0, 120.0, 600.0);
    h.select(2);
    h.menu_press("Slideshow");
    assert!(h.slideshow_active());
    h.slideshow_tick(Duration::from_secs(3));
    h.key(Named::ArrowRight);
    h.slideshow_settle();
    h.key(Named::Escape);
    assert!(!h.slideshow_active());
    assert_eq!(h.selected_entry(), Some(2));
    assert_eq!(h.grid_top(), 120.0);
    assert_eq!(h.lightbox_index(), None);

    // The same from the Edit screen, which stays open behind the show.
    h.open(1);
    h.menu_press("Slideshow");
    assert!(h.slideshow_active());
    assert_eq!(h.slideshow_path(), Some(photos[1].clone()));
    h.key(Named::Escape);
    assert_eq!(h.lightbox_index(), Some(1));
    assert!(!h.slideshow_active());
}

#[test]
fn keys_do_not_reach_the_screen_behind_the_show() {
    let _x = exclusive();
    let dir = tempdir("behind");
    let photos = pngs(&dir, 3);
    let mut h = Harness::new(config(&photos, Vec::new()));
    h.open(0);
    h.menu_press("Slideshow");
    h.key(Named::ArrowRight);
    h.slideshow_settle();
    assert_eq!(h.lightbox_index(), Some(0), "the open photo did not step");
    h.key(Named::Escape);
    assert_eq!(h.lightbox_index(), Some(0), "Escape left only the show");
}

#[test]
fn a_failed_slide_is_skipped_with_a_note_and_all_failing_exits() {
    let _x = exclusive();
    let dir = tempdir("fail");
    let mut photos = pngs(&dir, 3);
    let bad = dir.join("bad.png");
    std::fs::write(&bad, b"this is not an image").unwrap();
    photos[1] = bad.clone();
    let mut h = show(&photos);
    assert_eq!(h.slideshow_path(), Some(photos[0].clone()));
    h.slideshow_tick(Duration::from_secs(3));
    assert_eq!(h.slideshow_path(), Some(photos[2].clone()), "skipped");
    assert!(
        h.library_status().contains("bad.png"),
        "status: {}",
        h.library_status()
    );
    h.slideshow_tick(Duration::from_secs(3));
    assert_eq!(h.slideshow_path(), Some(photos[0].clone()), "skip stays");

    // A first slide that fails starts on the next.
    let mut h = show(&[bad.clone(), photos[0].clone()]);
    assert_eq!(h.slideshow_path(), Some(photos[0].clone()));
    h.slideshow_tick(Duration::from_secs(3));
    assert_eq!(h.slideshow_path(), Some(photos[0].clone()), "one left");

    // Every slide failing leaves the show, with a note.
    let bad2 = dir.join("bad2.png");
    std::fs::write(&bad2, b"nor is this").unwrap();
    let mut h = show(&[bad, bad2]);
    h.slideshow_settle();
    assert!(!h.slideshow_active());
    assert!(
        h.library_status().contains("could be shown"),
        "status: {}",
        h.library_status()
    );
}

#[test]
fn entry_points_route_to_the_selection_the_folder_and_the_photo() {
    let _x = exclusive();
    let dir = tempdir("route");
    let photos = pngs(&dir, 5);

    // Two or more selected: the selection.
    let mut h = two_folders(&photos, 3);
    h.select(0);
    h.select_range_to(1);
    h.menu_press("Slideshow");
    assert_eq!(h.slideshow_paths(), photos[0..2].to_vec());
    h.key(Named::Escape);

    // One selected: its folder, from that photo.
    h.select(4);
    h.menu_press("Slideshow");
    assert_eq!(h.slideshow_paths(), photos[3..5].to_vec());
    assert_eq!(h.slideshow_path(), Some(photos[4].clone()));
    h.key(Named::Escape);

    // The folder header's Play and the folder's right-click menu: that folder,
    // whatever is selected.
    h.press_header_play(0);
    assert_eq!(h.slideshow_paths(), photos[0..3].to_vec());
    h.key(Named::Escape);
    h.folder_menu_press(1, "Slideshow");
    assert_eq!(h.slideshow_paths(), photos[3..5].to_vec());
    h.key(Named::Escape);

    // The shortcut runs what the menu item runs.
    h.command_key("4");
    assert!(h.slideshow_active());
    h.key(Named::Escape);

    // The Edit screen's Play starts from the open photo, through every shown.
    h.open(3);
    h.press_edit_play();
    assert_eq!(h.slideshow_paths(), photos.to_vec());
    assert_eq!(h.slideshow_path(), Some(photos[3].clone()));
    h.key(Named::Escape);
}

#[test]
fn the_show_respects_the_filter() {
    let _x = exclusive();
    let dir = tempdir("filter");
    let photos = pngs(&dir, 3);
    let mut h = Harness::new(config(&photos, Vec::new()));
    h.search("p1");
    h.menu_press("Slideshow");
    assert_eq!(h.slideshow_paths(), vec![photos[1].clone()]);
    h.key(Named::Escape);
    h.search("nothing matches this");
    let (on, why) = h.menu_item("Slideshow").unwrap();
    assert!(!on);
    assert_eq!(why, "No photos are showing");
}

#[test]
fn every_slideshow_control_is_on_with_no_stub_reason() {
    let _x = exclusive();
    let dir = tempdir("rows");
    let photos = pngs(&dir, 2);
    let mut h = Harness::new(config(&photos, Vec::new()));
    assert_eq!(h.menu_item("Slideshow"), Some((true, "")));
    assert!(h.shortcut_listed("Slideshow"));
    assert_eq!(
        h.header_play_reason(0),
        (true, "Start a slideshow of this folder")
    );
    h.open(0);
    assert_eq!(h.control_reason("Play"), None);
    assert_eq!(h.menu_item("Slideshow"), Some((true, "")));
}

#[test]
fn an_edit_screen_start_leaves_the_saved_record_unchanged() {
    let _x = exclusive();
    let dir = tempdir("edit");
    let photos = pngs(&dir, 2);
    let mut h = Harness::new(config(&photos, Vec::new()));
    h.open(0);
    h.flush_render().unwrap();
    h.set_exposure(0.5);
    let sidecars = |d: &Path| -> Vec<(PathBuf, Vec<u8>)> {
        let mut all: Vec<_> = std::fs::read_dir(d)
            .unwrap()
            .flatten()
            .filter(|e| e.path().is_file())
            .map(|e| (e.path(), std::fs::read(e.path()).unwrap()))
            .collect();
        all.sort();
        all
    };
    let before = sidecars(&dir);
    let exposure = h.saved_exposure_live();
    h.press_edit_play();
    h.slideshow_tick(Duration::from_secs(3));
    h.key(Named::Space);
    h.key(Named::ArrowRight);
    h.slideshow_settle();
    h.key(Named::Escape);
    assert_eq!(sidecars(&dir), before, "nothing on disk changed");
    assert_eq!(h.lightbox_index(), Some(0));
    assert_eq!(h.saved_exposure_live(), exposure);
    h.undo_edit();
    assert_ne!(
        h.saved_exposure_live(),
        exposure,
        "the edit is still undoable"
    );
}

#[test]
fn a_slide_shows_the_saved_edits() {
    let _x = exclusive();
    let dir = tempdir("edited");
    let photos = pngs(&dir, 1);
    let mut h = show(&photos);
    h.slideshow_settle();
    let plain = h.slideshow_pixels().expect("the slide loaded");
    h.key(Named::Escape);
    h.open(0);
    h.flush_render().unwrap();
    h.set_exposure(1.0);
    h.press_edit_play();
    h.slideshow_settle();
    let edited = h.slideshow_pixels().expect("the slide loaded");
    assert_ne!(plain, edited);
}

#[test]
fn single_view_opens_the_photo_alone_and_goes_back() {
    let _x = exclusive();
    let dir = tempdir("single");
    let photos = pngs(&dir, 3);
    let mut h = Harness::new(config(&photos, Vec::new()));
    assert_eq!(h.single_view_offer(), (false, "Select a photo first"));
    h.select(1);
    assert_eq!(h.single_view_offer(), (true, ""));
    h.press_single_view();
    assert_eq!(h.lightbox_index(), Some(1));
    assert_eq!(
        h.single_view_offer(),
        (false, "The open photo is already showing alone")
    );

    // From a side by side compare it returns to the one photo.
    h.flush_render().unwrap();
    h.set_compare(CompareMode::AB);
    assert_eq!(h.single_view_offer(), (true, ""));
    h.press_single_view();
    assert_eq!(h.compare_mode(), Some(CompareMode::Off));

    h.back_to_library();
    assert_eq!(h.lightbox_index(), None);
    assert_eq!(h.selected_entry(), Some(1));
}

// Milestone B: the timeline over the real app store and index, the viewer,
// and Small Pictures.

use fotella_app::metadata::SidecarMetadata;
use fotella_catalog::{CatalogIndex, Scanner};
use fotella_ui::metadata::MetadataStore;

/// The app's store over a real index of `dir`, every photo projected.
fn real_store(dir: &Path, db: &Path, photos: &[PathBuf]) -> Arc<SidecarMetadata> {
    let mut index = CatalogIndex::open(db).unwrap();
    let scanned = Scanner::with_defaults().scan(dir).unwrap();
    index.upsert_all(&scanned).unwrap();
    let store = SidecarMetadata::new(index, None);
    assert_eq!(store.project_all(photos).unwrap().projected, photos.len());
    Arc::new(store)
}

fn with_store(photos: &[PathBuf], store: Arc<dyn MetadataStore>) -> Harness {
    let mut c = config(photos, Vec::new());
    c.metadata = store;
    Harness::new(c)
}

fn set_mtime(p: &Path, unix: u64) {
    std::fs::File::options()
        .write(true)
        .open(p)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(unix))
        .unwrap();
}

#[test]
fn the_timeline_groups_real_capture_dates_newest_first() {
    let _x = exclusive();
    let root = tempdir("timeline");
    let dir = root.join("photos");
    std::fs::create_dir_all(&dir).unwrap();
    let a =
        fotella_app::fixtures::write_photo_taken(&dir, "a.jpg", b"2019:05:05 10:00:00").unwrap();
    let b =
        fotella_app::fixtures::write_photo_taken(&dir, "b.jpg", b"2019:05:20 10:00:00").unwrap();
    let c =
        fotella_app::fixtures::write_photo_taken(&dir, "c.jpg", b"2021:07:04 08:00:00").unwrap();
    // No EXIF: the app's own derivation dates it by its file time, 2020-01.
    let d = fotella_app::fixtures::write_photo(&dir, "d.jpg").unwrap();
    set_mtime(&d, 1_577_836_800);
    // Scanned into the index but never projected: its row has no capture
    // date, so it is undated.
    let e = fotella_app::fixtures::write_photo(&dir, "e.jpg").unwrap();
    let dated = [a.clone(), b.clone(), c.clone(), d.clone()];
    let store = real_store(&dir, &root.join("index.sqlite"), &dated);
    let photos = vec![a.clone(), b.clone(), c.clone(), d.clone(), e.clone()];

    let mut h = with_store(&photos, store.clone());
    assert_eq!(h.menu_item("Timeline"), Some((true, "")));
    assert!(h.shortcut_listed("Timeline"));
    h.menu_press("Timeline");
    let rows = |h: &Harness| h.timeline_rows().expect("the timeline is open");
    assert_eq!(
        rows(&h),
        vec![
            ("2021-07".to_owned(), 1),
            ("2020-01".to_owned(), 1),
            ("2019-05".to_owned(), 2),
            ("No date".to_owned(), 1),
        ]
    );

    // Choosing a month makes its first shown photo current; Escape moves
    // nothing.
    h.select(4);
    h.key(Named::Escape);
    assert_eq!(h.timeline_rows(), None);
    assert_eq!(h.selected_entry(), Some(4));
    h.menu_press("Timeline");
    h.key(Named::ArrowDown);
    h.key(Named::ArrowDown);
    assert_eq!(h.timeline_cursor(), Some(2));
    h.key(Named::Enter);
    assert_eq!(h.timeline_rows(), None);
    assert_eq!(h.selected_entry(), Some(0), "a.jpg, the first of 2019-05");

    // An override moves a photo between months, seen at the next opening.
    store.set_capture_date(&c, "2019-05-30 12:00").unwrap();
    h.menu_press("Timeline");
    assert_eq!(
        rows(&h),
        vec![
            ("2020-01".to_owned(), 1),
            ("2019-05".to_owned(), 3),
            ("No date".to_owned(), 1),
        ]
    );
    h.timeline_pick(1);
    assert_eq!(h.selected_entry(), Some(0));

    // A hidden photo is not counted while the library hides it.
    h.select(3);
    h.menu_press("Hide");
    h.menu_press("Timeline");
    assert_eq!(
        rows(&h),
        vec![("2019-05".to_owned(), 3), ("No date".to_owned(), 1)]
    );
    h.key(Named::Escape);
    // Nor a photo the search filters out.
    h.search("b.jpg");
    h.menu_press("Timeline");
    assert_eq!(rows(&h), vec![("2019-05".to_owned(), 1)]);
}

#[test]
fn a_store_without_dates_leaves_the_timeline_off() {
    let _x = exclusive();
    let dir = tempdir("nodates");
    let photos = pngs(&dir, 2);
    let mut h = Harness::new(config(&photos, Vec::new()));
    assert_eq!(
        h.menu_item("Timeline"),
        Some((
            false,
            "The timeline needs a catalog index with capture dates"
        ))
    );
    h.command_key("5");
    assert_eq!(h.timeline_rows(), None);
}

fn listing(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut all: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| {
            let p = e.path();
            let bytes = if p.is_file() {
                std::fs::read(&p).unwrap()
            } else {
                Vec::new()
            };
            (p, bytes)
        })
        .collect();
    all.sort();
    all
}

fn viewer_on(file: &Path) -> Harness {
    let mut c = config(&[], Vec::new());
    c.viewer = Some(file.to_path_buf());
    let mut h = Harness::new(c);
    h.viewer_settle();
    h
}

#[test]
fn the_viewer_steps_through_siblings_and_writes_nothing() {
    let _x = exclusive();
    let dir = tempdir("viewer");
    let photos = pngs(&dir, 3);
    std::fs::write(dir.join("notes.txt"), b"not a photo").unwrap();
    // A sidecar beside the photos, made by an ordinary edit, whose bytes must
    // not move.
    let mut editor = Harness::new(config(&photos, Vec::new()));
    editor.open(1);
    editor.flush_render().unwrap();
    editor.set_exposure(0.5);
    drop(editor);
    assert!(
        std::fs::read_dir(&dir).unwrap().count() > 4,
        "a sidecar exists"
    );
    let before = listing(&dir);

    let mut h = viewer_on(&photos[1]);
    let (at, files, shown) = h.viewer_state().unwrap();
    assert_eq!(at, photos[1]);
    assert_eq!(files, photos, "the folder's stills only, by name");
    assert_eq!(shown, Some(Ok((60, 40))));
    h.key(Named::ArrowRight);
    h.viewer_settle();
    assert_eq!(h.viewer_state().unwrap().0, photos[2]);
    h.key(Named::ArrowRight);
    h.viewer_settle();
    assert_eq!(
        h.viewer_state().unwrap().0,
        photos[2],
        "the end does not wrap"
    );
    h.key(Named::ArrowLeft);
    h.key(Named::ArrowLeft);
    h.viewer_settle();
    assert_eq!(h.viewer_state().unwrap().0, photos[0]);
    assert!(!h.viewer_closing());
    h.key(Named::Escape);
    assert!(h.viewer_closing());
    h.menu_exit();
    drop(h);
    assert_eq!(listing(&dir), before, "the folder is byte-identical");
}

#[test]
fn the_viewer_says_why_a_file_cannot_be_shown() {
    let _x = exclusive();
    let dir = tempdir("viewer-bad");
    let h = viewer_on(&dir.join("gone.png"));
    let (_, _, shown) = h.viewer_state().unwrap();
    assert!(
        matches!(shown, Some(Err(ref e)) if e.contains("no such file")),
        "{shown:?}"
    );
    let bad = dir.join("bad.png");
    std::fs::write(&bad, b"not an image").unwrap();
    let h = viewer_on(&bad);
    let (_, _, shown) = h.viewer_state().unwrap();
    assert!(
        matches!(shown, Some(Err(ref e)) if e.contains("bad.png")),
        "{shown:?}"
    );
}

#[test]
fn small_pictures_off_hides_only_small_stills() {
    let _x = exclusive();
    let dir = tempdir("small");
    let small = png(&dir, "small.png", 100, 100);
    let large = png(&dir, "large.png", 1000, 800);
    let odd = dir.join("odd.png");
    std::fs::write(&odd, b"no header to read").unwrap();
    let photos = vec![small, large, odd];
    let mut h = Harness::new(config(&photos, Vec::new()));
    assert_eq!(h.menu_item("Small Pictures"), Some((true, "")));
    assert!(h.small_pictures_on());
    assert_eq!(h.shown_entries(), vec![0, 1, 2]);

    // The current photo is the one hidden: the selection moves off it.
    h.select(0);
    h.menu_press("Small Pictures");
    h.small_pictures_settle();
    assert!(!h.small_pictures_on());
    assert_eq!(h.shown_entries(), vec![1, 2], "unmeasurable stays shown");
    assert_ne!(h.selected_entry(), Some(0));

    h.menu_press("Small Pictures");
    h.small_pictures_settle();
    assert!(h.small_pictures_on());
    assert_eq!(h.shown_entries(), vec![0, 1, 2]);
}
