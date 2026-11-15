//! P4-I9: the editor and viewer end to end, through `Harness`, over the real
//! sidecar store, loader and index.
//!
//! One flow per surface: a photo opened on the Edit screen, edited through its
//! controls (exposure, straighten, a crop dragged on the stage), saved,
//! reopened, undone and redone; the stage resampled from a larger source; the
//! slideshow under reduced motion and the single-file viewer; the timeline and
//! Small Pictures. Every alignment-sensitive pixel assertion goes through
//! `StageOracle` (`tests/support/stage_oracle.rs`). The depth of each surface
//! stays in its own `p4_i*.rs` file.
//!
//! No test opens a window, so nothing here proves drawing. Fixtures are painted
//! in this file; nothing is read from a fixtures directory.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use fotella_app::edits::SidecarEdits;
use fotella_app::metadata::SidecarMetadata;
use fotella_app::thumbs::ThumbLoader;
use fotella_catalog::{CatalogIndex, Scanner};
use fotella_core::{MemoryGovernor, MotionChoice};
use fotella_edit::{render, FinalCropStack, Op, OpKind, Rendered, StackRecord};
use fotella_ui::edit::EditStore;
use fotella_ui::gallery::{self, Entry, Harness};
use fotella_ui::theme;
use iced::keyboard::key::Named;

#[path = "../../fotella-edit/tests/support/non_flat.rs"]
mod non_flat;
#[path = "support/stage_oracle.rs"]
mod stage_oracle;

use stage_oracle::{Frame, StageOracle};

const WINDOW: (f32, f32) = (1600.0, 1100.0);

fn governor() -> MemoryGovernor {
    fotella_core::PerformanceSettings::default()
        .memory_governor()
        .expect("default performance settings provide a governor")
}

fn tempdir(name: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("fotella-p4-i9-{name}-{n}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

/// A triangle wave on each channel, so no region is flat and every pixel sits
/// on a gradient or an edge (Q13).
fn wave(w: u32, h: u32) -> Frame {
    let tri = |at: u32, slope: u32| -> u32 {
        let p = (at * slope) % 400;
        if p < 200 {
            p
        } else {
            400 - p
        }
    };
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            rgba.extend_from_slice(&[
                (40 + tri(x, 7) / 2) as u8,
                (30 + tri(y, 9) / 2) as u8,
                (50 + tri(x + y, 5) / 2) as u8,
                255,
            ]);
        }
    }
    (w, h, rgba)
}

fn save_png(dir: &Path, name: &str, frame: &Frame) -> PathBuf {
    let path = dir.join(name);
    let (w, h, rgba) = frame;
    image::save_buffer(&path, rgba, *w, *h, image::ColorType::Rgba8).unwrap();
    path
}

fn config(photos: &[PathBuf], edits: Arc<dyn EditStore>) -> gallery::Config {
    let work = tempdir("work");
    let governor = governor();
    gallery::Config {
        title: String::new(),
        entries: photos
            .iter()
            .map(|p| Entry {
                path: p.clone(),
                caption: p.file_name().unwrap().to_string_lossy().into_owned(),
            })
            .collect(),
        folders: Vec::new(),
        loader: Arc::new(
            ThumbLoader::open_with_governor(
                &work.join("thumbs"),
                gallery::THUMB_EDGE,
                governor.clone(),
            )
            .unwrap(),
        ),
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
            governor,
            source: Arc::from(fotella_image::display::platform_source()),
            gpu: Err("the test opens no GPU device".to_string()),
        }),
    }
}

fn store() -> SidecarEdits {
    SidecarEdits::with_governor(governor())
}

/// A V3 record holding only a saturation, the state an edited V3 photo starts
/// from. V3 is the record the tier 2 reference renders; a non-RAW photo starts
/// as V1, which `render_linear_diagnostic` refuses (contract Q4).
fn seeded_v3(photo: &Path) -> SidecarEdits {
    let edits = store();
    let record = FinalCropStack::from_ops([Op::Saturation(1.3)]).unwrap();
    edits.save_record(photo, &StackRecord::V3(record)).unwrap();
    edits
}

fn sidecar(dir: &Path) -> Vec<u8> {
    std::fs::read(dir.join(fotella_app::sidecar::FOTELLA_SIDECAR)).unwrap()
}

fn listing(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut all: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .filter(|e| e.path().is_file())
        .map(|e| (e.path(), std::fs::read(e.path()).unwrap()))
        .collect();
    all.sort();
    all
}

fn stage(h: &Harness) -> Frame {
    h.stage_pixels().expect("a rendered stage")
}

fn v3_of(record: &StackRecord) -> FinalCropStack {
    match record {
        StackRecord::V3(s) => s.clone(),
        other => panic!("expected a V3 record, found {other:?}"),
    }
}

/// The record with `kind` taken out, the state before that edit.
fn without(record: &StackRecord, kind: OpKind) -> StackRecord {
    let ops = v3_of(record)
        .ops()
        .into_iter()
        .filter(|op| op.kind() != kind);
    StackRecord::V3(FinalCropStack::from_ops(ops).unwrap())
}

/// The box point a frame fraction lands on, from the stage's own layout.
fn at(h: &Harness, frac: (f32, f32)) -> (f32, f32) {
    let (shown, origin) = h.stage_layout().expect("a frame on the stage");
    let (corner, _) = h.stage_box().expect("a frame on the stage");
    (
        origin.0 + frac.0 * shown.0 - corner.0,
        origin.1 + frac.1 * shown.1 - corner.1,
    )
}

/// Drag the crop's top left corner from the frame's corner to `to`, as the
/// stage's mouse areas report it.
fn drag_crop_corner(h: &mut Harness, to: (f32, f32)) {
    h.open_crop_tool();
    h.flush_render().unwrap();
    let (from, to) = (at(h, (0.0, 0.0)), at(h, to));
    h.drag_crop_at_stage(from, to);
    h.flush_render().unwrap();
}

/// The reference for the stage: the painted source resampled to the proxy the
/// stage rendered from, then rendered in process. The proxy's size comes from
/// the harness; its pixels never do.
fn reference_for(h: &Harness, record: &StackRecord, source: &Frame) -> Frame {
    let (pw, ph, _) = h.stage_proxy().expect("a proxy");
    let resampled = StageOracle::resample(source, pw.max(ph));
    assert_eq!(
        (resampled.0, resampled.1),
        (pw, ph),
        "the reference resample lands on the proxy's size"
    );
    StageOracle::reference(record, &resampled, h.source_id().unwrap())
}

fn crop_of(record: &StackRecord) -> Option<fotella_edit::CropRect> {
    match v3_of(record).get(OpKind::Crop) {
        Some(Op::Crop(r)) => Some(r),
        _ => None,
    }
}

#[test]
fn an_edited_photo_holds_the_oracle_through_save_reopen_undo_and_redo() {
    const W: u32 = 640;
    const H: u32 = 480;
    let dir = tempdir("round-trip");
    let source = wave(W, H);
    let photo = save_png(&dir, "wave.png", &source);
    let mut h = Harness::new(config(
        std::slice::from_ref(&photo),
        Arc::new(seeded_v3(&photo)),
    ));
    h.set_window(WINDOW.0, WINDOW.1);
    h.open(0);
    h.flush_render().unwrap();
    assert!(h.record_is_v3_editable());
    assert!(h.stage_rendered());
    let (pw, ph, proxy) = h.stage_proxy().unwrap();
    assert_eq!((pw, ph), (W, H), "this flow's proxy is 1:1 with the source");
    assert_eq!(proxy, source.2, "the proxy is the painted source");

    // Edit through the controls, in the order a user would.
    h.set_exposure(0.9);
    h.set_straighten(2.5);
    drag_crop_corner(&mut h, (0.12, 0.10));
    let record = h.saved_record().unwrap();
    let stack = v3_of(&record);
    assert_eq!(stack.get(OpKind::Exposure), Some(Op::Exposure(0.9)));
    assert_eq!(stack.get(OpKind::Straighten), Some(Op::Straighten(2.5)));
    assert_eq!(stack.get(OpKind::Saturation), Some(Op::Saturation(1.3)));
    let crop = crop_of(&record).expect("the drag stored a crop");
    assert!(
        (crop.x - 0.12).abs() < 0.01 && (crop.y - 0.10).abs() < 0.01,
        "{crop:?}"
    );
    assert!(
        (crop.x + crop.w - 1.0).abs() < 0.01 && (crop.y + crop.h - 1.0).abs() < 0.01,
        "{crop:?}"
    );

    let edited = stage(&h);
    let expected = reference_for(&h, &record, &source);
    StageOracle::assert_matches("edited", &edited, &expected);
    // Paired positive control: the state before the exposure edit.
    let control = reference_for(&h, &without(&record, OpKind::Exposure), &source);
    StageOracle::assert_control("edited", &edited, &control);

    // Save and reopen: tier 1, the record and the stage bytes are identical,
    // and opening writes nothing.
    let saved = sidecar(&dir);
    h.reopen();
    h.flush_render().unwrap();
    assert_eq!(h.saved_record().unwrap(), record);
    assert!(stage(&h) == edited, "reopen changed the stage bytes");
    assert_eq!(sidecar(&dir), saved, "reopen rewrote the sidecar");
    // A fresh gallery over a fresh store reads the same record and renders the
    // same stage.
    let mut fresh = Harness::new(config(std::slice::from_ref(&photo), Arc::new(store())));
    fresh.set_window(WINDOW.0, WINDOW.1);
    fresh.open(0);
    fresh.flush_render().unwrap();
    assert_eq!(fresh.saved_record().unwrap(), record);
    assert!(
        stage(&fresh) == edited,
        "a fresh open changed the stage bytes"
    );
    drop(fresh);

    // Undo takes the crop off; the stage follows and still holds the oracle.
    assert_eq!(h.history_offered(), (true, false));
    h.undo_edit();
    let undone = h.saved_record().unwrap();
    assert_eq!(crop_of(&undone), None, "undo removed the crop");
    assert_eq!(
        v3_of(&undone).get(OpKind::Straighten),
        Some(Op::Straighten(2.5))
    );
    h.flush_render().unwrap();
    let after_undo = stage(&h);
    assert_ne!(
        (after_undo.0, after_undo.1),
        (edited.0, edited.1),
        "the uncropped frame is larger"
    );
    let expected_undo = reference_for(&h, &undone, &source);
    StageOracle::assert_matches("undone", &after_undo, &expected_undo);

    // Redo puts the same record and the same stage bytes back.
    assert_eq!(h.history_offered(), (true, true));
    h.redo_edit();
    h.flush_render().unwrap();
    assert_eq!(h.saved_record().unwrap(), record);
    assert!(stage(&h) == edited, "redo changed the stage bytes");
}

/// The resample case, owed by name to P4-I9 (contract section 12, "Non-flat
/// guard, Q13", the "Scope of the derivation" row; P4-I2 departures ruling,
/// item 8). The source is larger than the stage's room, so the stage renders
/// from a proxy the Edit screen downscaled from it: the comparison is not 1:1
/// with the source. The seam is `Harness::set_window`, which sets the room
/// that `proxy_edge` fits the photo to; no Harness method was added.
#[test]
fn a_stage_resampled_from_a_larger_source_holds_the_oracle() {
    // Under the 2560 edge the loader decodes at, so the proxy's downscale is
    // the only resample on the path. Neither side is a multiple of 64, and a
    // proxy edge always is, so the factor is never an integer on any host.
    const SW: u32 = 1900;
    const SH: u32 = 1425;
    let dir = tempdir("resample");
    let source = wave(SW, SH);
    let photo = save_png(&dir, "large.png", &source);
    let mut h = Harness::new(config(
        std::slice::from_ref(&photo),
        Arc::new(seeded_v3(&photo)),
    ));
    // Pin the scale factor so the proxy edge is the same on every host.
    h.set_scale_factor(1.0);
    h.set_window(800.0, 600.0);
    h.open(0);
    h.flush_render().unwrap();
    h.set_exposure(1.0);
    h.set_straighten(-2.0);
    h.flush_render().unwrap();
    assert_eq!(h.base_long_edge(), Some(SW), "the base is the whole source");

    let (pw, ph, proxy) = h.stage_proxy().expect("a proxy");
    eprintln!("resample: source {SW}x{SH}, proxy {pw}x{ph}");
    assert!(pw < SW && ph < SH, "the proxy is downscaled: {pw}x{ph}");
    assert_ne!(SW % pw, 0, "a non-integer factor, so footprints differ");
    let resampled = StageOracle::resample(&source, pw.max(ph));
    assert!(
        resampled.2 == proxy,
        "the stage's proxy is the documented resample of the source"
    );

    let record = h.saved_record().unwrap();
    let id = h.source_id().unwrap();
    let actual = stage(&h);
    let expected = StageOracle::reference(&record, &resampled, id);
    let shifted: Vec<Frame> = [(1, 0), (0, 1)]
        .into_iter()
        .map(|(dx, dy)| {
            let moved = StageOracle::shift_source(&source, dx, dy);
            StageOracle::reference(&record, &StageOracle::resample(&moved, pw.max(ph)), id)
        })
        .collect();
    StageOracle::assert_matches_resampled("resampled", &actual, &expected, &shifted);
    let control = StageOracle::reference(&without(&record, OpKind::Exposure), &resampled, id);
    StageOracle::assert_control("resampled", &actual, &control);
}

/// A non-RAW photo starts as V1, the flow a user meets first. V1 has no tier 2
/// reference (contract Q4), so this is tier 1 only: byte identity with the byte
/// renderer on the stage's proxy. It is NOT the named oracle.
#[test]
fn a_fresh_photo_edits_as_v1_and_reopens_byte_identical() {
    let dir = tempdir("v1");
    let source = wave(320, 240);
    let photo = save_png(&dir, "fresh.png", &source);
    let mut h = Harness::new(config(std::slice::from_ref(&photo), Arc::new(store())));
    h.set_window(WINDOW.0, WINDOW.1);
    h.open(0);
    h.flush_render().unwrap();
    h.set_exposure(0.7);
    // WI-15 (step 26): Straighten combined with Crop moves the record to
    // version 3, so this version 1 test crops without straightening.
    drag_crop_corner(&mut h, (0.1, 0.1));
    let record = h.saved_record().unwrap();
    let StackRecord::V1(stack) = &record else {
        panic!("a fresh PNG saves as V1, found {record:?}");
    };
    assert_eq!(stack.get(OpKind::Exposure), Some(Op::Exposure(0.7)));
    assert_eq!(stack.get(OpKind::Straighten), None);
    assert!(stack.get(OpKind::Crop).is_some());

    let (pw, ph, proxy) = h.stage_proxy().unwrap();
    let Rendered::Byte {
        width,
        height,
        rgba,
    } = render(&record, pw, ph, &proxy, h.source_id().unwrap()).unwrap()
    else {
        panic!("a version 1 record rendered in float");
    };
    let actual = stage(&h);
    assert_eq!((actual.0, actual.1), (width, height));
    non_flat::assert_non_flat(&rgba, width, height, 0.02);
    non_flat::assert_shift_fails(&rgba, width, height, |a, b| a == b);
    assert!(
        actual.2 == rgba,
        "the V1 stage differs from the byte renderer"
    );

    h.reopen();
    h.flush_render().unwrap();
    assert_eq!(h.saved_record().unwrap(), record);
    assert!(stage(&h).2 == rgba, "reopen changed the V1 stage bytes");
}

/// WI-15 (step 26): the final-crop twin of the test above. Straighten, then a
/// crop, on a fresh PNG moves the record to the final-crop engine once (a fresh
/// photo is version 4, so the move lands on its parity twin, version 5). The
/// saved record keeps the other ops, holds no version 1 undo steps, reopens
/// identical, and no corner is bare: the version 5 straighten keeps the frame
/// and zooms to fill it.
#[test]
fn straighten_then_crop_on_a_fresh_photo_promotes_once_and_leaves_no_bare_corner() {
    let dir = tempdir("v3-promote");
    let source = wave(320, 240);
    let photo = save_png(&dir, "fresh.png", &source);
    let mut h = Harness::new(config(std::slice::from_ref(&photo), Arc::new(store())));
    h.set_window(WINDOW.0, WINDOW.1);
    h.open(0);
    h.flush_render().unwrap();
    h.set_exposure(0.7);
    h.set_straighten(2.0);
    assert!(
        matches!(h.saved_record().unwrap(), StackRecord::V1(_)),
        "straighten alone stays version 1"
    );
    drag_crop_corner(&mut h, (0.15, 0.15));
    let status = h.status();
    assert!(
        status.contains("This photo now uses the newer edit engine"),
        "{status}"
    );
    let record = h.saved_record().unwrap();
    let v3 = v3_of(&record);
    assert_eq!(v3.get(OpKind::Exposure), Some(Op::Exposure(0.7)));
    assert_eq!(v3.get(OpKind::Straighten), Some(Op::Straighten(2.0)));
    assert!(v3.get(OpKind::Crop).is_some());
    // The undo history starts at the move: only the crop is a step.
    let mut undone = v3.clone();
    undone.undo().unwrap();
    assert!(
        undone.journal_is_empty(),
        "version 1 undo steps survived the move"
    );

    let (pw, ph, proxy) = h.stage_proxy().unwrap();
    let Rendered::Float(image) = render(&record, pw, ph, &proxy, h.source_id().unwrap()).unwrap()
    else {
        panic!("a version 3 record rendered bytes");
    };
    // The drag moved the top-left corner only. The bounding-box straighten of
    // versions 1 to 3 would leave the other corners bare; the parity
    // straighten zooms to fill, so all four are opaque.
    assert_eq!(record.render_version(), fotella_edit::RenderVersion::V5);
    let (iw, ih) = (image.width() as usize, image.height() as usize);
    for (name, i) in [
        ("top-left", 0),
        ("top-right", iw - 1),
        ("bottom-left", (ih - 1) * iw),
        ("bottom-right", ih * iw - 1),
    ] {
        assert!(
            image.pixels()[i][3] > 0.99,
            "the {name} corner is not opaque"
        );
    }

    h.reopen();
    h.flush_render().unwrap();
    assert_eq!(h.saved_record().unwrap(), record);
}

/// Restores the process-wide motion setting when the test ends, even after a
/// failure. Only this test in the binary touches it.
struct MotionRestore;

impl Drop for MotionRestore {
    fn drop(&mut self) {
        theme::set_motion(MotionChoice::Auto);
    }
}

#[test]
fn the_slideshow_honours_reduced_motion_and_the_viewer_writes_nothing() {
    let _restore = MotionRestore;
    let dir = tempdir("show");
    let photos: Vec<PathBuf> = (0..3)
        .map(|i| save_png(&dir, &format!("p{i}.png"), &wave(64 + i, 48)))
        .collect();

    // An edit on the Edit screen, then the show from there.
    let mut h = Harness::new(config(&photos, Arc::new(store())));
    h.open(1);
    h.flush_render().unwrap();
    h.set_exposure(0.8);
    let saved = listing(&dir);
    h.set_motion_choice(MotionChoice::On);
    assert_eq!(h.motion_choice(), MotionChoice::On);
    h.press_edit_play();
    assert!(h.slideshow_active());
    assert_eq!(h.slideshow_path(), Some(photos[1].clone()));
    assert!(h.slideshow_pixels().is_some(), "the first slide loaded");
    let dwell = h.slideshow_dwell().unwrap();

    // Reduced motion on: the next slide lands at once.
    h.slideshow_tick(dwell);
    assert_eq!(h.slideshow_path(), Some(photos[2].clone()));
    assert_eq!(h.transition_remaining(), Duration::ZERO);
    assert_eq!(h.slide_opacity(), 1.0);

    // Off: the next slide fades in from the old one.
    h.set_motion_choice(MotionChoice::Off);
    h.slideshow_tick(dwell);
    assert_eq!(h.slideshow_path(), Some(photos[0].clone()), "wrapped");
    assert!(h.transition_remaining() > Duration::ZERO);
    assert_eq!(h.slide_opacity(), 0.0);
    assert_eq!(h.slideshow_dwell(), Some(dwell), "dwell does not follow");

    h.key(Named::Escape);
    assert!(!h.slideshow_active());
    assert_eq!(h.lightbox_index(), Some(1), "back on the Edit screen");
    assert_eq!(listing(&dir), saved, "the show wrote nothing");
    drop(h);

    // The single-file viewer over the same folder steps and writes nothing.
    let before = listing(&dir);
    let mut c = config(&[], Arc::new(store()));
    c.viewer = Some(photos[1].clone());
    let mut v = Harness::new(c);
    v.viewer_settle();
    let (shown_at, files, shown) = v.viewer_state().expect("viewer mode");
    assert_eq!(shown_at, photos[1]);
    assert_eq!(files, photos, "the folder's stills, by name");
    assert_eq!(shown, Some(Ok((65, 48))));
    v.key(Named::ArrowRight);
    v.viewer_settle();
    assert_eq!(v.viewer_state().unwrap().0, photos[2]);
    assert!(!v.viewer_closing());
    v.key(Named::Escape);
    assert!(v.viewer_closing());
    drop(v);
    assert_eq!(listing(&dir), before, "the viewer wrote nothing");
}

#[test]
fn the_timeline_and_small_pictures_answer_over_a_real_library() {
    // The timeline, over the app's store on a real index.
    let root = tempdir("timeline");
    let dir = root.join("photos");
    std::fs::create_dir_all(&dir).unwrap();
    let a =
        fotella_app::fixtures::write_photo_taken(&dir, "a.jpg", b"2019:05:05 10:00:00").unwrap();
    let b =
        fotella_app::fixtures::write_photo_taken(&dir, "b.jpg", b"2021:07:04 08:00:00").unwrap();
    let photos = vec![a, b];
    let mut index = CatalogIndex::open(root.join("index.sqlite")).unwrap();
    index
        .upsert_all(&Scanner::with_defaults().scan(&dir).unwrap())
        .unwrap();
    let meta = SidecarMetadata::new(index, None);
    assert_eq!(meta.project_all(&photos).unwrap().projected, 2);
    let mut c = config(&photos, Arc::new(store()));
    c.metadata = Arc::new(meta);
    let mut h = Harness::new(c);
    assert_eq!(h.menu_item("Timeline"), Some((true, "")));
    h.menu_press("Timeline");
    assert_eq!(
        h.timeline_rows(),
        Some(vec![("2021-07".to_owned(), 1), ("2019-05".to_owned(), 1)])
    );
    assert_eq!(h.timeline_cursor(), Some(0));
    h.timeline_pick(1);
    assert_eq!(h.timeline_rows(), None, "a pick closes the timeline");
    assert_eq!(h.selected_entry(), Some(0), "a.jpg, 2019-05");

    // Small Pictures hides a still under the threshold and nothing else.
    let dir = tempdir("small");
    let small = save_png(&dir, "small.png", &wave(100, 100));
    let large = save_png(&dir, "large.png", &wave(1000, 800));
    let mut h = Harness::new(config(&[small, large], Arc::new(store())));
    assert!(h.small_pictures_on());
    assert_eq!(h.shown_entries(), vec![0, 1]);
    h.menu_press("Small Pictures");
    h.small_pictures_settle();
    assert!(!h.small_pictures_on());
    assert_eq!(h.shown_entries(), vec![1]);
    h.menu_press("Small Pictures");
    h.small_pictures_settle();
    assert_eq!(h.shown_entries(), vec![0, 1]);
}
