//! P4-I5: compare and hold before/after. Every fixture goes through the real
//! sidecar store.
//!
//! The cross-path oracle below compares two entry points:
//!
//! - Pane path: `Harness` -> `render_v2_preview`
//!   (`crates/fotella-ui/src/gallery.rs:8756`, `fotella_edit::execute_plan_with`
//!   call) -> `execute_plan_with` (`crates/fotella-edit/src/execute.rs:190`) ->
//!   `PixelPath::Contiguous` arm (`execute.rs:304`) -> `linear_from_source`
//!   (`execute.rs:306`, a tile-source read at `SOURCE_READ_EDGE`) ->
//!   `render_contiguous_governed` (`crates/fotella-edit/src/render.rs:1176`).
//! - Reference: `LinearImage::from_srgb8` -> `render_linear_diagnostic`
//!   (`render.rs:1004`) -> `render_float_ops` (`render.rs:1013`).
//!
//! The point of divergence is `execute_plan_admitted` against
//! `render_linear_diagnostic`: source ingestion (tile read against whole-image
//! decode), and the op loop (`render.rs:1190` with governor leases against
//! `render.rs:1015` with none). Text also differs below the loop:
//! `render_text_float_governed` (`render.rs:1267`) against `render_text_float`
//! (`render.rs:1092`).
//!
//! What the two still share, stated so the oracle is not overread: the ordering
//! (`planned_float_ops`, `render.rs:1571`) and the non-Text kernels, reached
//! through `apply_float_op` (`render.rs:1023`, from `:1016` and from
//! `:1305`,`:1313`). So this proves ingestion, loop, leasing and text agreement,
//! and it does not independently prove a per-op kernel. A tiled pane is not
//! reachable: the interactive plan lowers to a proxy before tiles
//! (`crates/fotella-core/src/memory.rs:1652`) and `render_v2_preview` refuses a
//! tiled output, so no tiled fixture stands in here.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use fotella_app::edits::SidecarEdits;
use fotella_app::thumbs::ThumbLoader;
use fotella_core::MemoryGovernor;
use fotella_edit::{
    render, render_linear_diagnostic, CropRect, EditStack, FinalCropStack, FloatStack, Op, OpKind,
    Rendered, Rotate, StackRecord,
};
use fotella_image::linear::LinearImage;
use fotella_ui::edit::EditStore;
use fotella_ui::gallery::{self, CompareMode, Entry, Harness, PaneRole, ScaleMode};

#[path = "../../fotella-edit/tests/support/non_flat.rs"]
mod non_flat;

const W: u32 = 640;
const H: u32 = 480;
const WINDOW: (f32, f32) = (1600.0, 1100.0);

fn governor() -> MemoryGovernor {
    fotella_core::PerformanceSettings::default()
        .memory_governor()
        .expect("default performance settings provide a governor")
}

fn tempdir(name: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("fotella-p4-i5-{name}-{n}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

/// A triangle wave on each channel, so no region is flat.
fn photo(dir: &Path, name: &str, phase: u32) -> PathBuf {
    let tri = |at: u32, slope: u32| -> u32 {
        let p = (at * slope) % 400;
        if p < 200 {
            p
        } else {
            400 - p
        }
    };
    let path = dir.join(name);
    image::RgbaImage::from_fn(W, H, |x, y| {
        image::Rgba([
            (40 + tri(x + phase, 7) / 2) as u8,
            (30 + tri(y, 9) / 2) as u8,
            (50 + tri(x + y, 5) / 2) as u8,
            255,
        ])
    })
    .save_with_format(&path, image::ImageFormat::Png)
    .unwrap();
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

fn crop() -> CropRect {
    CropRect {
        x: 0.1,
        y: 0.15,
        w: 0.7,
        h: 0.6,
    }
}

fn geometry() -> Vec<Op> {
    vec![
        Op::Rotate(Rotate::Cw90),
        Op::Crop(crop()),
        Op::Straighten(3.0),
    ]
}

fn float_ops() -> Vec<Op> {
    let mut ops = geometry();
    ops.extend([Op::Exposure(0.9), Op::Saturation(1.4)]);
    ops
}

fn v1_ops() -> Vec<Op> {
    let mut ops = geometry();
    ops.extend([Op::Exposure(0.9), Op::Sepia(0.8)]);
    ops
}

#[derive(Clone, Copy, PartialEq)]
enum Version {
    V1,
    V2,
    V3,
}

fn record_of(version: Version, ops: Vec<Op>) -> StackRecord {
    match version {
        Version::V1 => StackRecord::V1(EditStack::from_ops(ops).unwrap()),
        Version::V2 => StackRecord::V2(FloatStack::from_ops(ops).unwrap()),
        Version::V3 => StackRecord::V3(FinalCropStack::from_ops(ops).unwrap()),
    }
}

fn save(photo: &Path, version: Version, ops: Vec<Op>) -> SidecarEdits {
    let edits = store();
    match record_of(version, ops) {
        StackRecord::V1(s) => edits.save(photo, &s).unwrap(),
        record => edits.save_record(photo, &record).unwrap(),
    }
    edits
}

fn open_flushed(photos: &[PathBuf], edits: SidecarEdits) -> Harness {
    let mut harness = Harness::new(config(photos, Arc::new(edits)));
    harness.set_window(WINDOW.0, WINDOW.1);
    harness.open(0);
    harness.flush_render().unwrap();
    harness
}

fn fixture(name: &str, version: Version, ops: Vec<Op>) -> (PathBuf, Harness) {
    let dir = tempdir(name);
    let p = photo(&dir, "wave.png", 0);
    let harness = open_flushed(std::slice::from_ref(&p), save(&p, version, ops));
    (dir, harness)
}

fn sidecar(dir: &Path) -> Vec<u8> {
    std::fs::read(dir.join(fotella_app::sidecar::FOTELLA_SIDECAR)).unwrap()
}

/// A pane's width, height and RGBA bytes.
type Frame = (u32, u32, Vec<u8>);

/// The two panes' pixels: left, right.
fn panes(harness: &Harness) -> (Frame, Frame) {
    let mut all = harness.pane_pixels();
    assert_eq!(all.len(), 2, "the stage is split");
    let right = all.pop().unwrap().expect("the right pane has landed");
    let left = all.pop().unwrap().expect("the left pane has landed");
    (left, right)
}

fn one_pane(harness: &Harness) -> Frame {
    let mut all = harness.pane_pixels();
    assert_eq!(all.len(), 1, "the stage is one pane");
    all.pop().unwrap().expect("the pane has landed")
}

fn rgb_distance(a: &[u8], b: &[u8]) -> (u8, f64) {
    assert_eq!(a.len(), b.len());
    let (mut linf, mut sum, mut count) = (0u8, 0u64, 0u64);
    for (pa, pb) in a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0) {
        for c in 0..3 {
            let d = pa[c].abs_diff(pb[c]);
            linf = linf.max(d);
            sum += u64::from(d);
            count += 1;
        }
    }
    (linf, sum as f64 / count.max(1) as f64)
}

/// Tier 2, pre-display sRGB8, lossless: L-infinity at most 1, MAE at most 0.02,
/// R, G and B only, divided by three.
fn passes(a: &[u8], b: &[u8]) -> bool {
    let (linf, mae) = rgb_distance(a, b);
    linf <= 1 && mae <= 0.02
}

fn reference(record: &StackRecord, w: u32, h: u32, rgba: &[u8], id: u64) -> (u32, u32, Vec<u8>) {
    let source = LinearImage::from_srgb8(w, h, rgba).unwrap();
    let out = render_linear_diagnostic(record, source, id).unwrap();
    (out.width(), out.height(), out.to_srgb8())
}

/// The Before record of `record`, built by hand from what the brief decides, not
/// from the code under test.
fn geometry_record(record: &StackRecord) -> StackRecord {
    let keep = |ops: Vec<Op>| -> Vec<Op> {
        ops.into_iter()
            .filter(|op| {
                matches!(
                    op.kind(),
                    OpKind::Rotate | OpKind::Crop | OpKind::Straighten
                )
            })
            .collect()
    };
    match record {
        StackRecord::V1(s) => StackRecord::V1(EditStack::from_ops(keep(s.ops())).unwrap()),
        StackRecord::V2(s) => StackRecord::V2(FloatStack::from_ops(keep(s.ops())).unwrap()),
        StackRecord::V3(s) => StackRecord::V3(FinalCropStack::from_ops(keep(s.ops())).unwrap()),
    }
}

fn guarded(what: &str, actual: &[u8], expected: &[u8], w: u32, h: u32) {
    assert_eq!(actual.len(), expected.len(), "{what}: sizes");
    assert_eq!(actual.len(), (w * h * 4) as usize, "{what}: frame size");
    non_flat::assert_non_flat(expected, w, h, 0.02);
    // The self-test runs on the actual compared buffers, on each axis, through
    // the oracle's own comparison function.
    non_flat::assert_shift_fails(expected, w, h, passes);
    non_flat::assert_shift_fails(actual, w, h, passes);
    let (linf, mae) = rgb_distance(actual, expected);
    eprintln!("{what}: {w}x{h} linf {linf} mae {mae:.6}");
    assert!(passes(actual, expected), "{what}: linf {linf} mae {mae}");
}

fn tier2(name: &str, version: Version, ops: Vec<Op>, text: bool) {
    let (_dir, mut harness) = fixture(name, version, ops);
    if text {
        // Text is the one op whose kernel call differs between the two paths.
        harness.type_text("Hi");
        harness.place_text(0.5, 0.5);
        harness.close_tools();
    }
    harness.set_compare(CompareMode::AB);
    harness.flush_render().unwrap();

    let ((bw, bh, before), (w, h, after)) = panes(&harness);
    assert_eq!((bw, bh), (w, h), "one frame in both panes");
    let (pw, ph, proxy) = harness.stage_proxy().expect("a proxy");
    let id = harness.source_id().unwrap();
    let record = harness.saved_record().unwrap();

    // Both frames came through the executor, as two runs. The reference takes no
    // run: `render_linear_diagnostic` never reaches `execute_plan_with`.
    let (after_run, before_run) = harness.pane_runs();
    let (after_run, before_run) = (
        after_run.expect("After ran"),
        before_run.expect("Before ran"),
    );
    assert_ne!(after_run, before_run, "two executor runs");

    let (rw, rh, expected_after) = reference(&record, pw, ph, &proxy, id);
    assert_eq!((rw, rh), (w, h), "After and its reference share a frame");
    guarded(&format!("{name} after"), &after, &expected_after, w, h);

    let (rw, rh, expected_before) = reference(&geometry_record(&record), pw, ph, &proxy, id);
    assert_eq!((rw, rh), (w, h), "Before and its reference share a frame");
    guarded(&format!("{name} before"), &before, &expected_before, w, h);

    // Paired positive control, the same comparison function and distance: the
    // Before pane against the After reference must not pass and must clear the
    // settled floor.
    assert!(!passes(&before, &expected_after), "{name}: control passed");
    let (_, global) = rgb_distance(&before, &expected_after);
    eprintln!("{name} control: global mae {global:.3}");
    assert!(global >= 8.0, "{name}: control mae {global}");
}

#[test]
fn v3_panes_agree_with_the_diagnostic_reference() {
    tier2("oracle-v3", Version::V3, float_ops(), false);
}

#[test]
fn v3_panes_agree_with_the_diagnostic_reference_through_text() {
    tier2("oracle-v3-text", Version::V3, float_ops(), true);
}

#[test]
fn v2_panes_agree_with_the_diagnostic_reference() {
    tier2("oracle-v2", Version::V2, float_ops(), false);
}

/// V1, TIER 1 ONLY. `render_linear_diagnostic` refuses V1 (contract Q4), so V1 has
/// no cross-path reference. This is byte identity of the pane, `render_banded`
/// (`crates/fotella-ui/src/gallery.rs`), against `fotella_edit::render` ->
/// `apply`, on one set of byte kernels. It separates the banded run from the
/// single buffer run and nothing more. It is NOT the named cross-path oracle.
#[test]
fn v1_panes_are_byte_identical_to_the_byte_renderer() {
    let (_dir, mut harness) = fixture("v1", Version::V1, v1_ops());
    harness.set_compare(CompareMode::AB);
    harness.flush_render().unwrap();
    let ((bw, bh, before), (w, h, after)) = panes(&harness);
    assert_eq!((bw, bh), (w, h), "one frame in both panes");
    assert_eq!(
        harness.pane_runs().1,
        None,
        "V1 does not reach the executor"
    );
    let (pw, ph, proxy) = harness.stage_proxy().unwrap();
    let id = harness.source_id().unwrap();
    let bytes = |record: &StackRecord| match render(record, pw, ph, &proxy, id).unwrap() {
        Rendered::Byte {
            width,
            height,
            rgba,
        } => (width, height, rgba),
        Rendered::Float(_) => panic!("a version 1 record rendered in float"),
    };
    let record = record_of(Version::V1, v1_ops());
    let same = |a: &[u8], b: &[u8]| a == b;
    for (what, actual, record) in [
        ("after", &after, record.clone()),
        ("before", &before, geometry_record(&record)),
    ] {
        let (rw, rh, expected) = bytes(&record);
        assert_eq!((rw, rh), (w, h), "{what}");
        non_flat::assert_non_flat(&expected, w, h, 0.02);
        non_flat::assert_shift_fails(&expected, w, h, same);
        non_flat::assert_shift_fails(actual, w, h, same);
        assert!(actual == &expected, "{what}: bytes differ");
    }
}

/// A shift of no pixels aligns Before with After best: the gradients of the two
/// panes correlate most at zero, so one fraction is one photo point in both.
fn best_shift(a: &[u8], b: &[u8], w: u32, h: u32) -> (i32, i32) {
    let green = |rgba: &[u8], x: i32, y: i32| -> f64 {
        f64::from(rgba[(y as usize * w as usize + x as usize) * 4 + 1])
    };
    let score = |dx: i32, dy: i32| -> f64 {
        let mut total = 0.0;
        for y in (8..h as i32 - 8).step_by(3) {
            for x in (8..w as i32 - 8).step_by(3) {
                let ga = green(a, x + 1, y) - green(a, x, y) + green(a, x, y + 1) - green(a, x, y);
                let (bx, by) = (x + dx, y + dy);
                let gb = green(b, bx + 1, by) - green(b, bx, by) + green(b, bx, by + 1)
                    - green(b, bx, by);
                total += ga * gb;
            }
        }
        total
    };
    let mut best = (0, 0, f64::MIN);
    for dy in -3..=3 {
        for dx in -3..=3 {
            let s = score(dx, dy);
            if s > best.2 {
                best = (dx, dy, s);
            }
        }
    }
    (best.0, best.1)
}

fn views_agree(harness: &Harness) -> Option<(u32, u32, u32, u32)> {
    let views = harness.pane_views();
    assert_eq!(views.len(), 2);
    assert_eq!(
        views[0].1, views[1].1,
        "both panes draw one texture rectangle"
    );
    views[0].1
}

#[test]
fn panes_share_one_viewport_on_a_rotated_cropped_frame() {
    // Both panes' mouse areas send the same messages with the same room point,
    // because both are drawn by one layout, so a gesture from either is one code
    // path. The harness's pan and wheel send those messages; the assertions read
    // each pane's own frame through the function the view draws with.
    let mut ops = geometry();
    ops.push(Op::Exposure(0.5));
    let (_dir, mut harness) = fixture("sync", Version::V3, ops);
    harness.set_compare(CompareMode::AB);
    harness.flush_render().unwrap();
    let ((bw, bh, before), (w, h, after)) = panes(&harness);
    assert_eq!((bw, bh), (w, h));
    assert_eq!(best_shift(&before, &after, w, h), (0, 0), "registered");

    let single_room = harness.stage_room();
    harness.set_mode(ScaleMode::Fill);
    harness.set_relative(3.0);
    harness.flush_render().unwrap();
    let start = harness.viewport().unwrap().centre;
    let rect = views_agree(&harness).expect("the zoomed view crops");

    // The pan from the left pane, then the wheel over the right: one viewport.
    harness.pan(-40.0, -30.0);
    let moved = harness.viewport().unwrap().centre;
    assert_ne!(moved, start, "the pan moved the view");
    let panned = views_agree(&harness).expect("the view still crops");
    assert_ne!(panned, rect, "both panes moved together");

    let (_, size) = harness.stage_box().unwrap();
    let pt = (size.0 * 0.25, size.1 * 0.25);
    let (corner, _) = harness.stage_box().unwrap();
    let room_pt = (corner.0 + pt.0, corner.1 + pt.1);
    let under = harness.pane_fraction(room_pt).unwrap();
    harness.wheel_at(pt, 2.0);
    let (corner, _) = harness.stage_box().unwrap();
    let still = harness
        .pane_fraction((corner.0 + pt.0, corner.1 + pt.1))
        .unwrap();
    assert!(
        (under.0 - still.0).abs() < 2e-2 && (under.1 - still.1).abs() < 2e-2,
        "zoom kept the photo point under the pointer: {under:?} {still:?}"
    );
    let zoomed = views_agree(&harness).expect("the view still crops");
    assert_ne!(zoomed, panned, "the zoom reached both panes");

    // Pan back the other way: the same one viewport moves both again.
    harness.pan(40.0, 30.0);
    views_agree(&harness);

    // A pane has half the stage's room, so leaving compare gives the room back.
    let (_, split) = harness.stage_box().unwrap();
    assert!(
        split.0 <= single_room.0 / 2.0 + 1.0,
        "{split:?} {single_room:?}"
    );
}

#[test]
fn mode_transitions_tools_and_closing() {
    let (_dir, mut harness) = fixture("modes", Version::V1, v1_ops());
    let roles = |h: &Harness| h.pane_views().iter().map(|v| v.0).collect::<Vec<_>>();
    assert_eq!(harness.compare_mode(), Some(CompareMode::Off));
    assert!(harness.compare_offered());

    harness.set_compare(CompareMode::AB);
    harness.flush_render().unwrap();
    assert_eq!(harness.compare_mode(), Some(CompareMode::AB));
    assert_eq!(roles(&harness), [PaneRole::Before, PaneRole::After]);
    harness.set_compare(CompareMode::AA);
    harness.flush_render().unwrap();
    assert_eq!(roles(&harness), [PaneRole::After, PaneRole::After]);
    let (left, right) = panes(&harness);
    assert_eq!(left, right, "A A shows After twice");

    // Every stage tool exits compare, and refuses it while open.
    for tool in [
        "crop",
        "straighten",
        "red-eye",
        "text",
        "retouch",
        "neutral",
    ] {
        harness.set_compare(CompareMode::AB);
        harness.flush_render().unwrap();
        assert_eq!(harness.compare_mode(), Some(CompareMode::AB), "{tool}");
        harness.open_stage_tool(tool);
        assert_eq!(harness.compare_mode(), Some(CompareMode::Off), "{tool}");
        assert!(!harness.compare_offered(), "{tool}: not offered while open");
        harness.set_compare(CompareMode::AB);
        assert_eq!(harness.compare_mode(), Some(CompareMode::Off), "{tool}");
        harness.hold_press();
        assert_eq!(roles(&harness), [PaneRole::After], "{tool}: hold refused");
        harness.close_stage_tool(tool);
        harness.flush_render().unwrap();
        assert!(harness.compare_offered(), "{tool}: offered once closed");
    }

    // A hold running when a tool opens is let go.
    harness.hold_press();
    harness.flush_render().unwrap();
    assert_eq!(roles(&harness), [PaneRole::Before]);
    harness.open_stage_tool("crop");
    assert_eq!(roles(&harness), [PaneRole::After]);
    harness.close_stage_tool("crop");
    harness.flush_render().unwrap();

    harness.set_compare(CompareMode::AB);
    harness.flush_render().unwrap();
    harness.back_to_library();
    assert_eq!(harness.compare_mode(), None, "closing ends compare");
    harness.open(0);
    harness.flush_render().unwrap();
    assert_eq!(
        harness.compare_mode(),
        Some(CompareMode::Off),
        "reopened off"
    );
}

#[test]
fn stage_tools_exit_compare_on_float_records() {
    // Retouch and the neutral picker are version 1 tools: they stay shut on a
    // float record, so the version 1 test above carries them.
    for version in [Version::V2, Version::V3] {
        let (_dir, mut harness) = fixture("tools-float", version, float_ops());
        for tool in ["crop", "straighten", "red-eye", "text"] {
            harness.set_compare(CompareMode::AB);
            harness.flush_render().unwrap();
            harness.open_stage_tool(tool);
            if harness.compare_offered() {
                // Version 2 keeps the final frame tools off, so nothing opened
                // and compare stays.
                assert!(version == Version::V2, "{tool}");
                assert_eq!(harness.compare_mode(), Some(CompareMode::AB), "{tool}");
                continue;
            }
            assert_eq!(harness.compare_mode(), Some(CompareMode::Off), "{tool}");
            harness.close_stage_tool(tool);
            harness.flush_render().unwrap();
        }
    }
}

fn hold_case(name: &str, version: Version, ops: Vec<Op>) {
    let (dir, mut harness) = fixture(name, version, ops);
    let file = sidecar(&dir);
    let (w, h, after) = one_pane(&harness);

    // Pressed: Before. It differs from After; it is the geometry-only frame.
    harness.hold_press();
    harness.flush_render().unwrap();
    let (bw, bh, before) = one_pane(&harness);
    assert_eq!((bw, bh), (w, h));
    assert_ne!(before, after, "{name}: pressed shows Before");

    // Each of the three ends restores After, byte-identical.
    harness.hold_release();
    assert_eq!(one_pane(&harness), (w, h, after.clone()), "{name}: release");
    harness.hold_press();
    assert_eq!(one_pane(&harness).2, before, "{name}: held Before reused");
    harness.hold_leave();
    assert_eq!(one_pane(&harness), (w, h, after.clone()), "{name}: leave");
    harness.hold_press();
    harness.hold_focus_lost();
    assert_eq!(one_pane(&harness), (w, h, after.clone()), "{name}: focus");

    // Hold over both panes of a split stage: Before twice, then back.
    harness.set_compare(CompareMode::AA);
    harness.flush_render().unwrap();
    let (split_left, _) = panes(&harness);
    harness.hold_press();
    harness.flush_render().unwrap();
    let (l, r) = panes(&harness);
    assert_eq!(l, r, "{name}: Before in both panes");
    assert_ne!(l.2, split_left.2, "{name}: and it is not After");
    harness.hold_release();
    let (back, _) = panes(&harness);
    assert_eq!(back, split_left, "{name}: split After restored");

    assert_eq!(sidecar(&dir), file, "{name}: nothing written");
}

#[test]
fn hold_shows_before_and_restores_after_v1() {
    hold_case("hold-v1", Version::V1, v1_ops());
}

#[test]
fn hold_shows_before_and_restores_after_v2() {
    hold_case("hold-v2", Version::V2, float_ops());
}

#[test]
fn hold_shows_before_and_restores_after_v3() {
    hold_case("hold-v3", Version::V3, float_ops());
}

#[test]
fn sliders_move_after_only() {
    let (_dir, mut harness) = fixture("slider", Version::V3, float_ops());
    harness.set_compare(CompareMode::AB);
    harness.flush_render().unwrap();
    let (before, after) = panes(&harness);
    harness.set_exposure(0.2);
    harness.flush_render().unwrap();
    let (before2, after2) = panes(&harness);
    assert_eq!(before2, before, "a slider leaves Before alone");
    assert_ne!(after2, after, "a slider changes After");
}

#[test]
fn a_render_in_flight_cannot_cross_panes() {
    // A job carrying both panes is in flight when a frame-changing redo arrives.
    let (_dir, mut harness) = fixture("race", Version::V3, vec![Op::Exposure(0.9)]);
    harness.apply_crop(crop());
    harness.flush_render().unwrap();
    harness.set_compare(CompareMode::AB);
    harness.flush_render().unwrap();
    let cropped = panes(&harness);

    // The undo changes the geometry, so the job must make a new Before.
    harness.undo_edit();
    assert!(harness.start_render(), "the job started");
    let record = harness.saved_record().unwrap();
    let frame = harness.stage_proxy().unwrap();
    harness.redo_edit();
    assert!(harness.render_dirty(), "the redo waits for the job");
    harness.land_render();

    // The stale job's frames land each in its own pane, and they are the uncropped
    // pair. The proxy is the one the job's edge asks for: read it from the stage.
    let (before, after) = panes(&harness);
    assert_eq!((before.0, before.1), (after.0, after.1));
    assert_ne!(
        (after.0, after.1),
        (cropped.1 .0, cropped.1 .1),
        "the job's frame"
    );
    assert_ne!(before.2, after.2, "Before and After did not swap into one");
    let id = harness.source_id().unwrap();
    let (fw, fh, proxy) = harness.stage_proxy().unwrap_or(frame);
    let (_, _, want_after) = reference(&record, fw, fh, &proxy, id);
    let (_, _, want_before) = reference(&geometry_record(&record), fw, fh, &proxy, id);
    assert!(passes(&after.2, &want_after), "After landed as After");
    assert!(passes(&before.2, &want_before), "Before landed as Before");
    assert!(!passes(&before.2, &want_after), "and not the reverse");

    // The next render answers the current record, cropped, in both panes.
    harness.flush_render().unwrap();
    assert_eq!(panes(&harness), cropped, "both panes are current");
}

#[test]
fn a_stale_serial_lands_on_no_pane() {
    let dir = tempdir("stale");
    let (p0, p1) = (photo(&dir, "a.png", 0), photo(&dir, "b.png", 37));
    let edits = save(&p0, Version::V3, float_ops());
    let edits_ops = FinalCropStack::from_ops(float_ops()).unwrap();
    edits.save_record(&p1, &StackRecord::V3(edits_ops)).unwrap();
    let mut harness = open_flushed(&[p0, p1], edits);
    harness.set_compare(CompareMode::AB);
    harness.flush_render().unwrap();
    assert!(harness.start_render());
    harness.open(1);
    harness.land_render();
    assert_eq!(
        harness.compare_mode(),
        Some(CompareMode::AB),
        "navigation keeps it"
    );
    harness.flush_render().unwrap();
    let (before, after) = panes(&harness);
    let record = harness.saved_record().unwrap();
    let (pw, ph, proxy) = harness.stage_proxy().unwrap();
    let id = harness.source_id().unwrap();
    assert!(passes(&after.2, &reference(&record, pw, ph, &proxy, id).2));
    assert!(passes(
        &before.2,
        &reference(&geometry_record(&record), pw, ph, &proxy, id).2
    ));
}

#[test]
fn undo_and_redo_rederive_both_panes_and_keep_the_mode() {
    for version in [Version::V1, Version::V2, Version::V3] {
        let ops = if version == Version::V1 {
            v1_ops()
        } else {
            float_ops()
        };
        let (_dir, mut harness) = fixture("undo", version, ops);
        harness.set_compare(CompareMode::AB);
        harness.flush_render().unwrap();
        let (before, after) = panes(&harness);
        harness.set_exposure(0.1);
        harness.flush_render().unwrap();
        let (_, moved) = panes(&harness);
        assert_ne!(moved, after);
        harness.undo_edit();
        harness.flush_render().unwrap();
        assert_eq!(harness.compare_mode(), Some(CompareMode::AB));
        let (b, a) = panes(&harness);
        assert_eq!((&b, &a), (&before, &after), "undo restores both");
        harness.redo_edit();
        harness.flush_render().unwrap();
        assert_eq!(panes(&harness).1, moved, "redo restores After");
        assert_eq!(panes(&harness).0, before, "and leaves Before");
    }
}
