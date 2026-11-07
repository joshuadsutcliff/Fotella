//! P4-I4: the viewport model. Zoom, pan and scale-mode state; the Q20
//! unprojection of the stage's pointer; resolution at 1:1. Every fixture goes
//! through the real sidecar store (`SidecarEdits`).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use fotella_app::edits::SidecarEdits;
use fotella_app::thumbs::ThumbLoader;
use fotella_core::{MemoryGovernor, MemoryKind};
use fotella_edit::{CropRect, EditStack, FinalCropStack, Op, OpKind, Rotate, StackRecord};
use fotella_ui::edit::{EditStore, RotateDir};
use fotella_ui::gallery::{self, Entry, Harness, ScaleMode};
use fotella_ui::loader::{Decoded, Loader, PhotoInfo};

const W: u32 = 200;
const H: u32 = 150;
const WINDOW: (f32, f32) = (1400.0, 1000.0);

fn governor() -> MemoryGovernor {
    fotella_core::PerformanceSettings::default()
        .memory_governor()
        .expect("default performance settings provide a governor")
}

fn tempdir(name: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("fotella-p4-i4-{name}-{n}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

/// A triangle wave on each channel, so no region is flat.
fn wave(width: u32, height: u32) -> image::RgbaImage {
    let tri = |at: u32, slope: u32| -> u32 {
        let phase = (at * slope) % 400;
        if phase < 200 {
            phase
        } else {
            400 - phase
        }
    };
    image::RgbaImage::from_fn(width, height, |x, y| {
        image::Rgba([
            (40 + tri(x, 9) / 2) as u8,
            (30 + tri(y, 11) / 2) as u8,
            (50 + tri(x + y, 5) / 2) as u8,
            255,
        ])
    })
}

fn photo_sized(dir: &Path, name: &str, width: u32, height: u32) -> PathBuf {
    let path = dir.join(name);
    wave(width, height)
        .save_with_format(&path, image::ImageFormat::Png)
        .unwrap();
    path
}

fn photo(dir: &Path) -> PathBuf {
    photo_sized(dir, "gradient.png", W, H)
}

fn config(photos: &[PathBuf], edits: Arc<dyn EditStore>) -> gallery::Config {
    let governor = governor();
    config_with(photos, edits, governor.clone(), governor, |l| l)
}

/// [`config`] with the loader's governor and the display's apart, and the
/// loader wrapped by `wrap`.
fn config_with(
    photos: &[PathBuf],
    edits: Arc<dyn EditStore>,
    loader_governor: MemoryGovernor,
    governor: MemoryGovernor,
    wrap: impl FnOnce(Arc<dyn Loader>) -> Arc<dyn Loader>,
) -> gallery::Config {
    let work = tempdir("work");
    let loader = wrap(Arc::new(
        ThumbLoader::open_with_governor(&work.join("thumbs"), gallery::THUMB_EDGE, loader_governor)
            .unwrap(),
    ));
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
            governor,
            source: Arc::from(fotella_image::display::platform_source()),
            gpu: Err("the test opens no GPU device".to_string()),
        }),
    }
}

fn save_v1(photo: &Path, ops: impl IntoIterator<Item = Op>) -> SidecarEdits {
    let edits = SidecarEdits::with_governor(governor());
    edits
        .save(photo, &EditStack::from_ops(ops).unwrap())
        .unwrap();
    edits
}

fn save_v3(photo: &Path, ops: impl IntoIterator<Item = Op>) -> SidecarEdits {
    let edits = SidecarEdits::with_governor(governor());
    let record = FinalCropStack::from_ops(ops).unwrap();
    edits.save_record(photo, &StackRecord::V3(record)).unwrap();
    edits
}

/// Open photo 0 in a window of `WINDOW`, rendered.
fn open_flushed(photos: &[PathBuf], edits: SidecarEdits) -> Harness {
    let mut harness = Harness::new(config(photos, Arc::new(edits)));
    harness.set_window(WINDOW.0, WINDOW.1);
    harness.open(0);
    harness.flush_render().unwrap();
    harness
}

/// [`open_flushed`] over one photo.
fn open_one(photo: &Path, edits: SidecarEdits) -> Harness {
    open_flushed(std::slice::from_ref(&photo.to_path_buf()), edits)
}

fn read_sidecar(dir: &Path) -> String {
    std::fs::read_to_string(dir.join(fotella_app::sidecar::FOTELLA_SIDECAR)).unwrap()
}

fn line_starting(text: &str, prefix: &str) -> Option<String> {
    text.lines()
        .find(|l| l.starts_with(prefix))
        .map(str::to_owned)
}

/// The box point a frame fraction lands on, from the stage's own layout: the
/// room point of the fraction, less the top left of the box that wraps the
/// visible frame (the origin the stage's mouse areas measure from).
fn at(harness: &Harness, frac: (f32, f32)) -> (f32, f32) {
    let (shown, origin) = harness.stage_layout().expect("a frame on the stage");
    let (corner, _) = harness.stage_box().expect("a frame on the stage");
    (
        origin.0 + frac.0 * shown.0 - corner.0,
        origin.1 + frac.1 * shown.1 - corner.1,
    )
}

/// A box point lies inside the visible frame's box.
fn in_room(harness: &Harness, pt: (f32, f32)) -> bool {
    let (_, size) = harness.stage_box().expect("a frame on the stage");
    pt.0 > 1.0 && pt.1 > 1.0 && pt.0 < size.0 - 1.0 && pt.1 < size.1 - 1.0
}

/// Crop `f` onto the open photo by dragging its two corners, the way a user
/// shapes a rectangle: the top left corner of the whole photo first, then the
/// bottom right. `view` runs before each drag, to set the viewport.
fn drag_crop(harness: &mut Harness, f: CropRect, view: &dyn Fn(&mut Harness)) {
    for corner in 0..2 {
        harness.open_crop_tool();
        harness.flush_render().unwrap();
        view(harness);
        harness.flush_render().unwrap();
        let (from, to) = if corner == 0 {
            ((0.0, 0.0), (f.x, f.y))
        } else {
            ((1.0, 1.0), (f.x + f.w, f.y + f.h))
        };
        let (from, to) = (at(harness, from), at(harness, to));
        harness.drag_crop_at_stage(from, to);
        harness.flush_render().unwrap();
    }
}

fn rect() -> CropRect {
    CropRect {
        x: 0.2,
        y: 0.3,
        w: 0.5,
        h: 0.4,
    }
}

// --------------------------------------------------------- crop by drag

#[test]
fn drag_crop_stores_the_apply_crop_rect_on_a_rotated_fixture() {
    let a = tempdir("rot-a");
    let b = tempdir("rot-b");
    let (pa, pb) = (photo(&a), photo(&b));

    let mut by_apply = open_one(&pa, save_v1(&pa, [Op::Rotate(Rotate::Cw90)]));
    by_apply.apply_crop(rect());
    let apply_line = line_starting(&read_sidecar(&a), "crop=").expect("apply_crop stores a crop");

    let mut by_drag = open_one(&pb, save_v1(&pb, [Op::Rotate(Rotate::Cw90)]));
    // The stage shows the rotated frame: taller than wide.
    let (shown, _) = by_drag.stage_layout().unwrap();
    assert!(
        shown.1 > shown.0,
        "a quarter turn swaps the frame: {shown:?}"
    );
    drag_crop(&mut by_drag, rect(), &|_| {});
    let drag_line = line_starting(&read_sidecar(&b), "crop=").expect("the drag stores a crop");

    assert_eq!(drag_line, apply_line, "byte-identical crop= lines");
}

#[test]
fn drag_crop_while_zoomed_and_panned_stores_the_same_rect() {
    let a = tempdir("zoom-a");
    let b = tempdir("zoom-b");
    let (pa, pb) = (photo(&a), photo(&b));
    let setup = CropRect {
        x: 0.2,
        y: 0.3,
        w: 0.4,
        h: 0.3,
    };
    // Shape the rectangle's bottom right corner from (0.6, 0.6) to (0.7, 0.7).
    let want = CropRect {
        x: 0.2,
        y: 0.3,
        w: 0.5,
        h: 0.4,
    };

    let mut by_apply = open_one(&pa, save_v1(&pa, []));
    by_apply.apply_crop(want);
    let apply_line = line_starting(&read_sidecar(&a), "crop=").unwrap();

    let mut by_drag = open_one(&pb, save_v1(&pb, []));
    by_drag.apply_crop(setup);
    // Pan before the tool opens: with the crop tool open a drag is a crop
    // drag, and the stage sends no pan.
    by_drag.set_mode(ScaleMode::Fill);
    by_drag.set_relative(1.6);
    by_drag.pan(-40.0, 30.0);
    by_drag.open_crop_tool();
    by_drag.flush_render().unwrap();
    let view = by_drag.viewport().unwrap();
    assert_eq!(view.mode, ScaleMode::Fill);
    assert!((view.centre.0 - 0.5).abs() > 1e-4 || (view.centre.1 - 0.5).abs() > 1e-4);
    let from = at(&by_drag, (0.6, 0.6));
    let to = at(&by_drag, (0.7, 0.7));
    assert!(
        in_room(&by_drag, from) && in_room(&by_drag, to),
        "{from:?} {to:?}"
    );
    // Not the Fit view: a naive divide by the visible box would miss.
    let (shown, _) = by_drag.stage_layout().unwrap();
    let room = by_drag.stage_room();
    assert!(shown.0 > room.0 || shown.1 > room.1);
    by_drag.drag_crop_at_stage(from, to);
    let drag_line = line_starting(&read_sidecar(&b), "crop=").unwrap();

    assert_eq!(drag_line, apply_line, "byte-identical crop= lines");
}

#[test]
fn drag_crop_on_a_v3_fixture_while_zoomed_stores_the_final_frame_rect() {
    let a = tempdir("v3-a");
    let b = tempdir("v3-b");
    let (pa, pb) = (photo(&a), photo(&b));
    let stored = CropRect {
        x: 0.12,
        y: 0.10,
        w: 0.50,
        h: 0.50,
    };
    let want = CropRect {
        x: 0.12,
        y: 0.10,
        w: 0.60,
        h: 0.55,
    };
    let ops = |c: CropRect| [Op::Crop(c), Op::Straighten(2.5)];

    let mut control = open_one(&pa, save_v3(&pa, ops(stored)));
    control.apply_crop(want);
    let control_text = read_sidecar(&a);

    let mut harness = open_one(&pb, save_v3(&pb, ops(stored)));
    harness.set_mode(ScaleMode::Fill);
    harness.set_relative(1.4);
    harness.pan(25.0, -20.0);
    harness.open_crop_tool();
    harness.flush_render().unwrap();
    // The corner of the stored rectangle, and where the user drags it.
    let from = at(&harness, (0.62, 0.60));
    let to = at(&harness, (0.72, 0.65));
    assert!(
        in_room(&harness, from) && in_room(&harness, to),
        "{from:?} {to:?}"
    );
    harness.drag_crop_at_stage(from, to);
    let text = read_sidecar(&b);

    assert_eq!(
        line_starting(&text, "crop="),
        line_starting(&control_text, "crop="),
        "the rectangle is in the stored final frame"
    );
    let StackRecord::V3(record) = harness.saved_record().unwrap() else {
        panic!("the record stays version 3")
    };
    assert_eq!(record.get(OpKind::Straighten), Some(Op::Straighten(2.5)));
    assert_eq!(
        line_starting(&text, "straighten="),
        line_starting(&control_text, "straighten=")
    );
}

// ------------------------------------------------------------ text

fn text_position(dir: &Path, harness: &Harness) -> [f32; 2] {
    let _ = dir;
    let StackRecord::V1(stack) = harness.saved_record().unwrap() else {
        panic!("a version 1 record")
    };
    let Some(Op::Text(text)) = stack.get(OpKind::Text) else {
        panic!("the text was stored")
    };
    text.position()
}

#[test]
fn text_placed_while_zoomed_and_panned_matches_the_same_photo_point_at_fit() {
    let point = (0.35_f32, 0.62_f32);
    let a = tempdir("text-fit");
    let b = tempdir("text-zoom");
    let (pa, pb) = (photo(&a), photo(&b));

    let mut fit = open_one(&pa, save_v1(&pa, []));
    fit.type_text("Hi");
    let p = at(&fit, point);
    fit.place_text_at_stage(p);
    let at_fit = text_position(&a, &fit);

    let mut zoomed = open_one(&pb, save_v1(&pb, []));
    zoomed.set_mode(ScaleMode::Fill);
    zoomed.set_relative(2.0);
    zoomed.pan(-60.0, 45.0);
    zoomed.flush_render().unwrap();
    zoomed.type_text("Hi");
    let p = at(&zoomed, point);
    assert!(in_room(&zoomed, p), "the point is on screen: {p:?}");
    zoomed.place_text_at_stage(p);
    let at_zoom = text_position(&b, &zoomed);

    for i in 0..2 {
        assert!(
            (at_fit[i] - at_zoom[i]).abs() < 1e-3,
            "fit {at_fit:?} vs zoomed {at_zoom:?}"
        );
    }
    assert!((at_fit[0] - point.0).abs() < 1e-3 && (at_fit[1] - point.1).abs() < 1e-3);
}

// ----------------------------------------------- viewport state tests

#[test]
fn the_viewport_starts_at_fit() {
    let dir = tempdir("defaults");
    let p = photo(&dir);
    let harness = open_one(&p, save_v1(&p, []));
    let v = harness.viewport().unwrap();
    assert!(v.mode == ScaleMode::Fit && v.relative == 1.0 && v.centre == (0.5, 0.5));
}

#[test]
fn a_mode_change_and_the_slider_move_the_viewport() {
    let dir = tempdir("state");
    let p = photo(&dir);
    let mut harness = open_one(&p, save_v1(&p, []));
    let (fit, _) = harness.stage_layout().unwrap();
    harness.set_mode(ScaleMode::Fill);
    assert_eq!(harness.viewport().unwrap().mode, ScaleMode::Fill);
    let (fill, _) = harness.stage_layout().unwrap();
    assert!(fill.0 > fit.0, "Fill is larger than Fit for a small photo");
    harness.set_relative(2.0);
    let (twice, _) = harness.stage_layout().unwrap();
    assert!((twice.0 / fill.0 - 2.0).abs() < 1e-3);
    harness.set_relative(1e6);
    assert_eq!(
        harness.viewport().unwrap().relative,
        fotella_ui::gallery::RELATIVE_MAX
    );
    harness.set_mode(ScaleMode::Fit);
    harness.set_relative(1.0);
    assert!(harness.viewport().unwrap().centre == (0.5, 0.5));
    assert_eq!(harness.stage_layout().unwrap().0, fit);
}

#[test]
fn panning_stops_at_the_photo_edge_and_does_not_move_a_fitting_axis() {
    let dir = tempdir("pan");
    let p = photo(&dir);
    let mut harness = open_one(&p, save_v1(&p, []));
    // At Fit nothing overflows, so a drag moves nothing.
    harness.pan(100.0, 100.0);
    assert_eq!(harness.viewport().unwrap().centre, (0.5, 0.5));
    harness.set_mode(ScaleMode::Fill);
    harness.set_relative(3.0);
    harness.pan(1e5, 1e5);
    let (shown, origin) = harness.stage_layout().unwrap();
    assert!(origin.0 <= 0.0 && origin.1 <= 0.0, "{origin:?}");
    let room = harness.stage_room();
    assert!(origin.0 + shown.0 >= room.0 - 1e-2 && origin.1 + shown.1 >= room.1 - 1e-2);
    harness.pan(-1e7, -1e7);
    let (shown, origin) = harness.stage_layout().unwrap();
    assert!((origin.0 + shown.0 - room.0).abs() < 1e-1 || shown.0 <= room.0);
    assert!((origin.1 + shown.1 - room.1).abs() < 1e-1);
}

#[test]
fn the_wheel_zooms_about_the_pointer() {
    let dir = tempdir("wheel");
    let p = photo(&dir);
    let mut harness = open_one(&p, save_v1(&p, []));
    harness.set_mode(ScaleMode::Fill);
    let pointer = (harness.stage_room().0 * 0.4, harness.stage_room().1 * 0.45);
    let under = |h: &Harness| {
        let (shown, origin) = h.stage_layout().unwrap();
        (
            (pointer.0 - origin.0) / shown.0,
            (pointer.1 - origin.1) / shown.1,
        )
    };
    let before = under(&harness);
    let (corner, _) = harness.stage_box().unwrap();
    harness.wheel_at((pointer.0 - corner.0, pointer.1 - corner.1), 3.0);
    assert!(harness.viewport().unwrap().relative > 1.3);
    let after = under(&harness);
    assert!(
        (before.0 - after.0).abs() < 1e-3 && (before.1 - after.1).abs() < 1e-3,
        "{before:?} -> {after:?}"
    );
}

#[test]
fn the_next_photo_opens_at_the_default_viewport() {
    let dir = tempdir("next");
    let first = photo_sized(&dir, "a.png", W, H);
    let second = photo_sized(&dir, "b.png", W, H);
    let mut harness = open_flushed(&[first.clone(), second], save_v1(&first, []));
    harness.set_mode(ScaleMode::Fill);
    harness.set_relative(2.0);
    harness.pan(10.0, 10.0);
    assert!(!harness.viewport().unwrap().is_default());
    harness.open(1);
    assert_eq!(harness.lightbox_index(), Some(1));
    assert!(harness.viewport().unwrap().is_default());
}

#[test]
fn the_viewport_is_kept_across_the_crop_tool_and_undo() {
    let dir = tempdir("keep");
    let p = photo(&dir);
    let mut harness = open_one(&p, save_v1(&p, []));
    harness.set_mode(ScaleMode::Fill);
    harness.set_relative(2.0);
    harness.pan(-30.0, 30.0);
    let before = harness.viewport().unwrap();
    harness.open_crop_tool();
    harness.flush_render().unwrap();
    assert_eq!(harness.viewport().unwrap(), before);
    harness.apply_crop(rect());
    harness.flush_render().unwrap();
    assert_eq!(harness.viewport().unwrap().mode, ScaleMode::Fill);
    assert_eq!(harness.viewport().unwrap().relative, 2.0);
    harness.undo_edit();
    harness.flush_render().unwrap();
    let after = harness.viewport().unwrap();
    assert_eq!((after.mode, after.relative), (before.mode, before.relative));
    // Re-clamped against the frame that is on the stage now.
    let (shown, origin) = harness.stage_layout().unwrap();
    let room = harness.stage_room();
    assert!(origin.0 <= 1e-3 && origin.0 + shown.0 >= room.0 - 1e-2);
    assert!(origin.1 <= 1e-3 && origin.1 + shown.1 >= room.1 - 1e-2);
}

// ----------------------------------------------- DPI, rotation, crop

#[test]
fn one_to_one_follows_the_window_scale_factor() {
    let dir = tempdir("dpi");
    let p = photo(&dir);
    let mut harness = open_one(&p, save_v1(&p, []));
    harness.set_mode(ScaleMode::Pixel1To1);
    harness.set_scale_factor(1.0);
    let (one, _) = harness.stage_layout().unwrap();
    harness.set_scale_factor(2.0);
    let (two, _) = harness.stage_layout().unwrap();
    assert_eq!(one, (W as f32, H as f32), "one frame pixel per point");
    assert!((one.0 / two.0 - 2.0).abs() < 1e-4 && (one.1 / two.1 - 2.0).abs() < 1e-4);
}

#[test]
fn a_quarter_turn_swaps_the_frame_the_viewport_lays_out() {
    let a = tempdir("turn-a");
    let b = tempdir("turn-b");
    let (pa, pb) = (photo(&a), photo(&b));
    let plain = open_one(&pa, save_v1(&pa, []));
    let turned = open_one(&pb, save_v1(&pb, [Op::Rotate(Rotate::Cw90)]));
    let (plain, _) = plain.stage_layout().unwrap();
    let (turned, _) = turned.stage_layout().unwrap();
    assert!(plain.0 > plain.1 && turned.1 > turned.0);
    assert!((plain.0 / plain.1 - turned.1 / turned.0).abs() < 1e-2);
}

#[test]
fn a_crop_makes_the_cropped_size_the_frame() {
    let dir = tempdir("cropped");
    let p = photo(&dir);
    let mut harness = open_one(&p, save_v1(&p, []));
    harness.apply_crop(CropRect {
        x: 0.0,
        y: 0.0,
        w: 0.5,
        h: 1.0,
    });
    harness.flush_render().unwrap();
    let (shown, _) = harness.stage_layout().unwrap();
    let want = (W as f32 * 0.5) / H as f32;
    assert!(
        (shown.0 / shown.1 - want).abs() < 2e-2,
        "{shown:?} vs {want}"
    );
}

// ------------------------------------------------- default regression

#[test]
fn the_default_viewport_shows_the_frame_as_the_stage_always_has() {
    for (w, h) in [(200, 150), (64, 48), (3000, 2000)] {
        let dir = tempdir("regress");
        let p = photo_sized(&dir, "gradient.png", w, h);
        let harness = open_one(&p, save_v1(&p, []));
        assert!(harness.viewport().unwrap().is_default());
        let (fw, fh, _) = harness.stage_pixels().unwrap();
        let room = harness.stage_room();
        // The stage's fit: never above 1.0, to the room.
        let s = (room.0 / fw as f32)
            .min(room.1 / fh as f32)
            .clamp(0.01, 1.0);
        let (shown, origin) = harness.stage_layout().unwrap();
        assert_eq!(shown, (fw as f32 * s, fh as f32 * s), "{w}x{h}");
        assert!((origin.0 - (room.0 - shown.0) / 2.0).abs() < 1e-3);
    }
}

// ---------------------------------------------------------- source scans

#[test]
fn the_stage_builds_its_hover_in_one_place() {
    let src = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../fotella-ui/src/gallery/edit_screen.rs"
    ));
    assert!(!src.contains("Message::Hover(p.x / w"));
    assert_eq!(
        src.matches("Message::Hover(").count(),
        1,
        "one site builds a stage hover"
    );
}

#[test]
fn effects_two_and_three_are_gone() {
    let dir = tempdir("tabs");
    let p = photo(&dir);
    let harness = open_one(&p, save_v1(&p, []));
    let names = harness.edit_control_names();
    assert!(names.contains(&"Effects"));
    assert!(!names.contains(&"Effects 2") && !names.contains(&"Effects 3"));
    let icons = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../fotella-ui/src/icons.rs"
    ));
    assert!(!icons.contains("BrushGreen") && !icons.contains("BrushBlue"));
}

// ------------------------------------------------------- resolution

#[test]
fn one_to_one_delivers_source_pixels_when_the_zoom_needs_them() {
    let dir = tempdir("detail");
    let (sw, sh) = (3000, 2000);
    let p = photo_sized(&dir, "big.png", sw, sh);
    let mut harness = open_one(&p, save_v1(&p, []));
    harness.read_facts();
    assert_eq!(
        harness.source_long_edge(),
        Some(sw),
        "the header size is known"
    );
    // Fit: the base is capped, and nothing is asked for.
    assert_eq!(harness.base_long_edge(), Some(2560));
    assert!(!harness.load_detail());

    harness.set_mode(ScaleMode::Pixel1To1);
    assert!(harness.load_detail(), "1:1 asks for the source-size photo");
    assert_eq!(harness.base_long_edge(), Some(sw));
    harness.flush_render().unwrap();
    let (w, h, rgba) = harness.stage_pixels().unwrap();
    assert_eq!((w, h), (sw, sh), "the stage renders at source size");

    let source = image::open(&p).unwrap().to_rgba8();
    for (x, y) in [(0, 0), (1500, 1000), (2999, 1999), (777, 1313)] {
        let i = ((y * w + x) * 4) as usize;
        assert_eq!(&rgba[i..i + 4], &source.get_pixel(x, y).0, "pixel {x},{y}");
    }
    // A second ask does nothing: the load is answered.
    assert!(!harness.load_detail());
}

#[test]
fn without_the_source_size_load_the_stage_is_capped_at_the_base() {
    let dir = tempdir("capped");
    let p = photo_sized(&dir, "big.png", 3000, 2000);
    let mut harness = open_one(&p, save_v1(&p, []));
    harness.set_mode(ScaleMode::Pixel1To1);
    harness.flush_render().unwrap();
    let (w, h, _) = harness.stage_pixels().unwrap();
    assert_eq!(w.max(h), 2560, "the render stops at what the base holds");
}

#[test]
fn the_viewport_is_kept_and_reclamped_across_a_rotate() {
    let dir = tempdir("keep-rotate");
    let p = photo(&dir);
    let mut harness = open_one(&p, save_v1(&p, []));
    harness.set_mode(ScaleMode::Fill);
    harness.set_relative(2.0);
    harness.pan(-80.0, 60.0);
    let before = harness.viewport().unwrap();
    let (wide, _) = harness.stage_layout().unwrap();
    harness.rotate(RotateDir::Right);
    harness.flush_render().unwrap();
    let after = harness.viewport().unwrap();
    assert_eq!((after.mode, after.relative), (before.mode, before.relative));
    let (turned, origin) = harness.stage_layout().unwrap();
    assert!(
        turned.1 > turned.0 && wide.0 > wide.1,
        "the stage shows the turned frame: {wide:?} -> {turned:?}"
    );
    let room = harness.stage_room();
    assert!(
        origin.0 <= 1e-3 && origin.0 + turned.0 >= room.0 - 1e-2,
        "{origin:?}"
    );
    assert!(
        origin.1 <= 1e-3 && origin.1 + turned.1 >= room.1 - 1e-2,
        "{origin:?}"
    );
}

// ============================================== review fixes (P4-I4 pass 2)

/// The room the harness gives the stage at `WINDOW`, hand-copied so the
/// arithmetic below stands on literals, not on the code under test.
const ROOM: (f32, f32) = (1128.0, 789.0);

fn assert_frac(got: Option<(f32, f32)>, want: (f32, f32), why: &str) {
    let got = got.unwrap_or_else(|| panic!("{why}: no fraction"));
    assert!(
        (got.0 - want.0).abs() < 1e-4 && (got.1 - want.1).abs() < 1e-4,
        "{why}: got {got:?}, want {want:?}"
    );
}

// ---- 6: the box-to-room conversion, against hand-computed fractions

#[test]
fn a_box_point_in_a_letterboxed_fit_view_maps_to_its_hand_computed_fraction() {
    // Frame 200x150 in room 1128x789, sf 1.0, Fit. Fit never enlarges, so
    // the frame is shown 200x150, centred: origin (464, 319.5). The box wraps
    // exactly the frame, so its top left is the room point (464, 319.5).
    // Box point (50, 75) is the room point (514, 394.5), which is
    // ((514-464)/200, (394.5-319.5)/150) = (0.25, 0.5).
    let dir = tempdir("hand-fit");
    let p = photo(&dir);
    let mut h = open_one(&p, save_v1(&p, []));
    h.set_scale_factor(1.0);
    assert_eq!(h.stage_room(), ROOM);
    assert_frac(h.hover_fraction_at_stage((50.0, 75.0)), (0.25, 0.5), "fit");
    // A corner of the box is a corner of the frame.
    assert_frac(h.hover_fraction_at_stage((0.0, 0.0)), (0.0, 0.0), "corner");
    assert_frac(
        h.hover_fraction_at_stage((200.0, 150.0)),
        (1.0, 1.0),
        "far corner",
    );
}

#[test]
fn a_box_point_in_a_filled_and_panned_view_maps_to_its_hand_computed_fraction() {
    // Fill: scale = max(1128/200, 789/150) = max(5.64, 5.26) = 5.64, and
    // relative 2.0 makes it 11.28, so the frame is shown 2256x1692. Both
    // axes overflow, so the box is the whole room (offset 0, 0).
    // The pan: the pointer goes to the box centre (564, 394.5), is pressed,
    // and moves by (-100, -80). The photo follows the pointer, so the frame
    // fraction at the room centre moves by (+100/2256, +80/1692).
    // Origin = room/2 - centre*shown = (564 - 1128 - 100, 394.5 - 846 - 80)
    //        = (-664, -531.5).
    // Box point (1000, 600) is the fraction
    // ((1000+664)/2256, (600+531.5)/1692) = (0.737589, 0.668735).
    let dir = tempdir("hand-fill");
    let p = photo(&dir);
    let mut h = open_one(&p, save_v1(&p, []));
    h.set_scale_factor(1.0);
    h.set_mode(ScaleMode::Fill);
    h.set_relative(2.0);
    h.pan(-100.0, -80.0);
    h.flush_render().unwrap();
    let (shown, origin) = h.stage_layout().unwrap();
    assert!((shown.0 - 2256.0).abs() < 0.01 && (shown.1 - 1692.0).abs() < 0.01);
    assert!((origin.0 + 664.0).abs() < 0.01 && (origin.1 + 531.5).abs() < 0.01);
    assert_frac(
        h.hover_fraction_at_stage((1000.0, 600.0)),
        (0.737_589, 0.668_735),
        "fill, panned",
    );
}

#[test]
fn a_box_point_at_one_to_one_on_a_double_density_display_maps_to_its_hand_computed_fraction() {
    // Pixel1To1 at sf 2.0: one frame pixel is half a point, base scale 0.5.
    // At this scale factor the room is 1128x790 (the status bar rounds
    // differently). Relative 1: the frame is shown 100x75, centred, origin
    // ((1128-100)/2, (790-75)/2) = (514, 357.5). Box point (25, 37.5) is the
    // room point (539, 395): (25/100, 37.5/75) = (0.25, 0.5).
    let dir = tempdir("hand-1to1");
    let p = photo(&dir);
    let mut h = open_one(&p, save_v1(&p, []));
    h.set_scale_factor(2.0);
    assert_eq!(h.stage_room(), (1128.0, 790.0));
    h.set_mode(ScaleMode::Pixel1To1);
    h.flush_render().unwrap();
    assert_frac(
        h.hover_fraction_at_stage((25.0, 37.5)),
        (0.25, 0.5),
        "1:1 fits",
    );

    // Relative 11: the scale is 0.5*11 = 5.5 and the frame is 1100x825.
    // x fits (1100 < 1128): origin x = 14. y overflows (825 > 790.5): origin
    // y = 395 - 0.5*825 = -17.5. The box is ((1128-1100)/2, 0) = (14, 0) with
    // size (1100, 790). Box point (100, 200) is the room point (114, 200):
    // ((114-14)/1100, (200+17.5)/825) = (0.090909, 0.263636).
    h.set_relative(11.0);
    h.flush_render().unwrap();
    let (shown, origin) = h.stage_layout().unwrap();
    assert!((shown.0 - 1100.0).abs() < 0.01 && (shown.1 - 825.0).abs() < 0.01);
    assert!((origin.0 - 14.0).abs() < 0.01 && (origin.1 + 17.5).abs() < 0.01);
    assert_frac(
        h.hover_fraction_at_stage((100.0, 200.0)),
        (0.090_909, 0.263_636),
        "1:1 one axis overflows",
    );
}

// ---- 1: the hover after a wheel zoom

#[test]
fn a_wheel_zoom_updates_the_hover_to_the_fraction_the_new_layout_puts_under_the_pointer() {
    let dir = tempdir("wheel-hover");
    let p = photo(&dir);
    let mut h = open_one(&p, save_v1(&p, []));
    h.set_scale_factor(1.0);
    h.type_text("Hi");
    // Letterboxed Fit: 200x150 in 1128x789. Hover near x = 0.1.
    let pt = at(&h, (0.1, 0.5));
    let (corner, _) = h.stage_box().unwrap();
    let room_pt = (pt.0 + corner.0, pt.1 + corner.1);
    assert_frac(h.hover_fraction_at_stage(pt), (0.1, 0.5), "before");
    h.wheel_at(pt, 3.0);
    h.click_text();
    let (shown, origin) = h.stage_layout().unwrap();
    let want = (
        (room_pt.0 - origin.0) / shown.0,
        (room_pt.1 - origin.1) / shown.1,
    );
    assert!(
        (want.0 - 0.1).abs() > 0.05,
        "the zoom moved the fraction under the pointer: {want:?}"
    );
    let stored = text_position(&dir, &h);
    assert!(
        (stored[0] - want.0).abs() < 1e-3 && (stored[1] - want.1).abs() < 1e-3,
        "stored {stored:?}, new layout puts {want:?} under the pointer"
    );
}

// ---- 2: the detail base

fn big_photo(name: &str) -> (PathBuf, PathBuf) {
    let dir = tempdir(name);
    let p = photo_sized(&dir, "big.png", 3000, 2000);
    (dir, p)
}

fn levels_line(dir: &Path) -> String {
    let text = read_sidecar(dir);
    text.lines()
        .filter(|l| l.contains("levels"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn auto_contrast_stores_the_same_op_before_and_after_a_one_to_one_visit() {
    let (a, pa) = big_photo("ac-plain");
    let mut plain = open_one(&pa, save_v1(&pa, []));
    plain.auto_contrast();
    let want = levels_line(&a);
    assert!(!want.is_empty(), "auto contrast stored levels");

    // Visited, and back at Fit.
    let (b, pb) = big_photo("ac-visit");
    let mut visit = open_one(&pb, save_v1(&pb, []));
    visit.read_facts();
    visit.set_mode(ScaleMode::Pixel1To1);
    assert!(visit.load_detail());
    visit.flush_render().unwrap();
    visit.set_mode(ScaleMode::Fit);
    visit.flush_render().unwrap();
    visit.auto_contrast();
    assert_eq!(levels_line(&b), want, "after a visit, back at Fit");

    // Still zoomed, the detail pixels held.
    let (c, pc) = big_photo("ac-zoomed");
    let mut zoomed = open_one(&pc, save_v1(&pc, []));
    zoomed.read_facts();
    zoomed.set_mode(ScaleMode::Pixel1To1);
    assert!(zoomed.load_detail());
    zoomed.flush_render().unwrap();
    assert!(zoomed.detail_held());
    zoomed.auto_contrast();
    assert_eq!(levels_line(&c), want, "while the detail pixels are held");
}

#[test]
fn the_default_view_renders_the_same_pixels_before_and_after_a_one_to_one_visit() {
    let (_dir, p) = big_photo("hash-visit");
    let mut h = open_one(&p, save_v1(&p, []));
    h.read_facts();
    let before = h.stage_hash().unwrap();
    h.set_mode(ScaleMode::Pixel1To1);
    assert!(h.load_detail());
    h.flush_render().unwrap();
    assert!(h.detail_held());
    assert_ne!(h.stage_hash().unwrap(), before, "1:1 shows other pixels");
    h.set_mode(ScaleMode::Fit);
    assert!(!h.detail_held(), "the detail pixels drop at the default");
    h.flush_render().unwrap();
    assert_eq!(h.stage_hash().unwrap(), before);
    assert_eq!(h.base_long_edge(), Some(2560));
    // A later re-entry loads again.
    h.set_mode(ScaleMode::Pixel1To1);
    assert!(h.load_detail(), "a re-entry asks for the source again");
    assert_eq!(h.base_long_edge(), Some(3000));
}

/// A loader that refuses any load above `limit` pixels.
struct Limited {
    inner: Arc<dyn Loader>,
    limit: u32,
}

impl Loader for Limited {
    fn load(&self, path: &Path, max_edge: u32) -> Result<Decoded, String> {
        if max_edge > self.limit {
            return Err(format!("the loader's limit is {} px", self.limit));
        }
        self.inner.load(path, max_edge)
    }

    fn info(&self, path: &Path) -> PhotoInfo {
        self.inner.info(path)
    }
}

#[test]
fn a_refused_source_size_load_names_the_limit_and_the_stage_still_renders() {
    let (_dir, p) = big_photo("refused-load");
    let g = governor();
    let cfg = config_with(
        std::slice::from_ref(&p),
        Arc::new(save_v1(&p, [])),
        g.clone(),
        g,
        |inner| Arc::new(Limited { inner, limit: 2560 }),
    );
    let mut h = Harness::new(cfg);
    h.set_window(WINDOW.0, WINDOW.1);
    h.open(0);
    h.flush_render().unwrap();
    h.read_facts();
    h.set_mode(ScaleMode::Pixel1To1);
    assert!(h.load_detail());
    let status = h.status();
    assert!(
        status.contains("limit is 2560 px") && status.contains("full size"),
        "{status}"
    );
    assert!(!h.detail_held());
    h.flush_render().unwrap();
    assert!(h.stage_rendered());
    let (w, hh, _) = h.stage_pixels().unwrap();
    assert_eq!(w.max(hh), 2560, "the zoom enlarges the fit base");
}

#[test]
fn a_source_size_photo_the_governor_refuses_is_not_kept() {
    let dir = tempdir("refused-lease");
    let p = photo_sized(&dir, "huge.png", 4000, 2667);
    // The display's governor holds the 2560 px stage frame (about 88 MB, 16 and 4 bytes a
    // pixel) but, with 30 MB left free, not the 42.7 MB source-size photo;
    // the loader decodes under its own governor.
    let display = MemoryGovernor::new(120 << 20).unwrap();
    let cfg = config_with(
        std::slice::from_ref(&p),
        Arc::new(save_v1(&p, [])),
        governor(),
        display.clone(),
        |l| l,
    );
    let mut h = Harness::new(cfg);
    h.set_window(WINDOW.0, WINDOW.1);
    h.open(0);
    h.flush_render().unwrap();
    h.read_facts();
    h.set_mode(ScaleMode::Pixel1To1);
    let squeeze = display
        .try_acquire(
            MemoryKind::CpuPixels,
            display.available_bytes() - (30 << 20),
        )
        .unwrap();
    assert!(h.load_detail());
    drop(squeeze);
    let status = h.status();
    assert!(
        status.contains("Could not hold the photo at full size") && status.contains("budget"),
        "{status}"
    );
    assert!(!h.detail_held());
    h.flush_render().unwrap();
    assert!(h.stage_rendered(), "the stage did not turn into an error");
    assert_eq!(h.base_long_edge(), Some(2560));
}

// ---- 8: the status line

#[test]
fn the_load_note_never_replaces_a_message_and_clears_only_itself() {
    let (_d, p) = big_photo("status");
    let mut h = open_one(&p, save_v1(&p, []));
    h.read_facts();
    h.undo_edit();
    let said = h.status();
    assert!(said.contains("Nothing to undo"), "{said}");
    h.set_mode(ScaleMode::Pixel1To1);
    assert_eq!(h.status(), said, "the note did not replace the message");
    assert!(h.load_detail());
    assert_eq!(h.status(), said, "the load did not clear the message");

    // With nothing on the line the note shows, and the load clears it.
    let (_d, q) = big_photo("status-note");
    let mut n = open_one(&q, save_v1(&q, []));
    n.read_facts();
    n.set_mode(ScaleMode::Pixel1To1);
    assert!(n.status().starts_with("Loading the photo at full size"));
    assert!(n.load_detail());
    assert_eq!(n.status(), "");
}

// ---- 4: resize and scale change

#[test]
fn a_scale_factor_change_re_evaluates_a_zoomed_view() {
    let (_d, p) = big_photo("rescale");
    let mut h = open_one(&p, save_v1(&p, []));
    h.read_facts();
    h.set_scale_factor(1.0);
    h.set_mode(ScaleMode::Pixel1To1);
    assert!(h.load_detail());
    h.flush_render().unwrap();
    h.pan(-1e5, -1e5);
    let (one, _) = h.stage_layout().unwrap();
    let stored = h.viewport().unwrap().centre;
    assert_eq!(one, (3000.0, 2000.0));
    assert!(!h.render_in_flight());

    h.set_scale_factor(2.0);
    let (two, _) = h.stage_layout().unwrap();
    assert_eq!(two, (1500.0, 1000.0), "the shown size follows");
    // The stored centre was held to the new room, not left past its clamp.
    let now = h.viewport().unwrap().centre;
    assert!(
        now.0 < stored.0 - 1e-3 || now.1 < stored.1 - 1e-3,
        "{stored:?} -> {now:?}"
    );

    // Fill: the edge the stage wants follows the scale factor, and the
    // render for it starts without another view message.
    let (_d, q) = big_photo("rescale-fill");
    let mut f = open_one(&q, save_v1(&q, []));
    f.read_facts();
    f.set_scale_factor(1.0);
    f.set_mode(ScaleMode::Fill);
    f.flush_render().unwrap();
    let edge = f.requested_edge().unwrap();
    assert_eq!(f.settled_edge(), Some(edge));
    assert!(!f.render_in_flight());
    f.set_scale_factor(2.0);
    assert!(f.requested_edge().unwrap() > edge);
    assert!(f.render_in_flight(), "the proxy follows the new factor");

    // A resize does the same.
    f.flush_render().unwrap();
    f.set_window(WINDOW.0 + 400.0, WINDOW.1 + 300.0);
    assert!(f.render_in_flight(), "the proxy follows the new window");
}

#[test]
fn a_resize_leaves_the_default_view_alone() {
    let (_d, p) = big_photo("resize-default");
    let mut h = open_one(&p, save_v1(&p, []));
    h.set_window(WINDOW.0 + 100.0, WINDOW.1 + 100.0);
    assert!(!h.render_in_flight());
    assert!(h.viewport().unwrap().is_default());
}

// ---- 5: the pan grab across a frame change

#[test]
fn a_frame_change_ends_a_pan_in_progress() {
    let dir = tempdir("grab");
    let p = photo(&dir);
    let mut h = open_one(&p, save_v1(&p, []));
    h.set_mode(ScaleMode::Fill);
    h.set_relative(2.0);
    let (_, size) = h.stage_box().unwrap();
    let mid = (size.0 / 2.0, size.1 / 2.0);

    let check = |h: &mut Harness, what: &str| {
        h.flush_render().unwrap();
        let before = h.viewport().unwrap().centre;
        let (_, size) = h.stage_box().unwrap();
        h.view_move_to((size.0 / 2.0 + 40.0, size.1 / 2.0 + 30.0));
        assert_eq!(
            h.viewport().unwrap().centre,
            before,
            "{what}: the pointer moved with no button down"
        );
        h.view_release();
    };

    h.view_move_to(mid);
    h.view_press();
    h.rotate(RotateDir::Right);
    check(&mut h, "rotate");

    let (_, size) = h.stage_box().unwrap();
    h.view_move_to((size.0 / 2.0, size.1 / 2.0));
    h.view_press();
    h.apply_crop(rect());
    check(&mut h, "crop apply");

    let (_, size) = h.stage_box().unwrap();
    h.view_move_to((size.0 / 2.0, size.1 / 2.0));
    h.view_press();
    h.undo_edit();
    check(&mut h, "undo of the crop");
}

// ---- 9: the other pointer tools, zoomed and panned

fn red_eye_region(h: &Harness) -> [f32; 4] {
    let op = match h.saved_record().unwrap() {
        StackRecord::V1(s) => s.get(OpKind::RedEye),
        StackRecord::V3(s) => s.get(OpKind::RedEye),
        other => panic!("unexpected record {other:?}"),
    };
    let Some(Op::RedEye(r)) = op else {
        panic!("a red-eye region was stored")
    };
    r.regions()[0]
}

fn zoom_and_pan(h: &mut Harness) {
    h.set_mode(ScaleMode::Fill);
    h.set_relative(2.0);
    h.pan(-60.0, 45.0);
    h.flush_render().unwrap();
}

fn red_eye_matches_fit(save: &dyn Fn(&Path) -> SidecarEdits) {
    let (from, to) = ((0.31_f32, 0.42_f32), (0.43_f32, 0.55_f32));
    let a = tempdir("redeye-fit");
    let pa = photo(&a);
    let mut fit = open_one(&pa, save(&pa));
    let (f, t) = (at(&fit, from), at(&fit, to));
    fit.drag_red_eye_at_stage(f, t);
    let at_fit = red_eye_region(&fit);

    let b = tempdir("redeye-zoom");
    let pb = photo(&b);
    let mut zoomed = open_one(&pb, save(&pb));
    zoom_and_pan(&mut zoomed);
    let (f, t) = (at(&zoomed, from), at(&zoomed, to));
    assert!(in_room(&zoomed, f) && in_room(&zoomed, t), "{f:?} {t:?}");
    zoomed.drag_red_eye_at_stage(f, t);
    let at_zoom = red_eye_region(&zoomed);
    for i in 0..4 {
        assert!(
            (at_fit[i] - at_zoom[i]).abs() < 1e-3,
            "fit {at_fit:?} vs zoomed {at_zoom:?}"
        );
    }
}

#[test]
fn a_red_eye_region_dragged_while_zoomed_and_panned_matches_fit_on_version_one() {
    red_eye_matches_fit(&|p| save_v1(p, []));
}

#[test]
fn a_red_eye_region_dragged_while_zoomed_and_panned_matches_fit_on_version_three() {
    let stored = CropRect {
        x: 0.1,
        y: 0.1,
        w: 0.8,
        h: 0.8,
    };
    red_eye_matches_fit(&move |p| save_v3(p, [Op::Crop(stored), Op::Straighten(2.5)]));
}

#[test]
fn the_neutral_picker_clicked_while_zoomed_and_panned_samples_the_photo_point_it_does_at_fit() {
    let point = (0.3525_f32, 0.6233_f32);
    let a = tempdir("pick-fit");
    let pa = photo(&a);
    let mut fit = open_one(&pa, save_v1(&pa, []));
    let at_fit = fit.pick_neutral_at_stage(at(&fit, point)).expect("sampled");

    let b = tempdir("pick-zoom");
    let pb = photo(&b);
    let mut zoomed = open_one(&pb, save_v1(&pb, []));
    zoom_and_pan(&mut zoomed);
    let p = at(&zoomed, point);
    assert!(in_room(&zoomed, p), "{p:?}");
    let at_zoom = zoomed.pick_neutral_at_stage(p).expect("sampled");
    assert_eq!(at_fit, at_zoom);
    // The sample is the pixel the fraction names (within the render's
    // rounding), not a default.
    let (x, y) = ((point.0 * W as f32) as u32, (point.1 * H as f32) as u32);
    let want = wave(W, H).get_pixel(x, y).0;
    for i in 0..3 {
        assert!(
            (i32::from(at_fit[i]) - i32::from(want[i])).abs() <= 2,
            "{at_fit:?} vs source {want:?}"
        );
    }
}
