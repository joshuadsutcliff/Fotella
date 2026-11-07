//! Falsifiers for the second P4-I2 commit: Q16 (text and red-eye on V3), Q15
//! (library history and rotate on V2 and V3) and the reset gap.
//!
//! These fixtures enter through the real sidecar store. V3 records are built
//! with `FinalCropStack::from_ops`. This file never calls `migrate_final_crop`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use fotella_app::edits::SidecarEdits;
use fotella_app::thumbs::ThumbLoader;
use fotella_core::MemoryGovernor;
use fotella_edit::{
    render_linear_diagnostic, CropRect, EditStack, FinalCropStack, FloatStack, Op, OpKind, RedEye,
    StackRecord, TextBox,
};
use fotella_image::linear::LinearImage;
use fotella_ui::edit::{EditStore, RotateDir};
use fotella_ui::gallery::{self, Entry, Harness};

#[path = "../../fotella-edit/tests/support/non_flat.rs"]
mod non_flat;

const MALFORMED: &str = "0=@future:a:b";
const UNDO_HEADER: &str = "[fotella.undo:gradient.png]";

fn governor() -> MemoryGovernor {
    fotella_core::PerformanceSettings::default()
        .memory_governor()
        .expect("default performance settings provide a governor")
}

fn tempdir(name: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("fotella-p4-i2b-{name}-{n}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

fn gradient() -> image::RgbaImage {
    image::RgbaImage::from_fn(64, 48, |x, y| {
        image::Rgba([
            (x * 3 + 24) as u8,
            (y * 4 + 32) as u8,
            ((x + y) * 2 + 48) as u8,
            255,
        ])
    })
}

fn photo(dir: &Path) -> PathBuf {
    let path = dir.join("gradient.png");
    gradient()
        .save_with_format(&path, image::ImageFormat::Png)
        .unwrap();
    path
}

const WAVE_W: u32 = 200;
const WAVE_H: u32 = 150;

/// A red-heavy triangle wave on each channel: steep gradients and regular edges
/// with no flat run and no clipping, and enough red for the red-eye kernel.
fn wave_rgba() -> Vec<u8> {
    let tri = |at: u32, slope: u32| -> u32 {
        let phase = (at * slope) % 400;
        if phase < 200 {
            phase
        } else {
            400 - phase
        }
    };
    let mut rgba = Vec::with_capacity((WAVE_W * WAVE_H * 4) as usize);
    for y in 0..WAVE_H {
        for x in 0..WAVE_W {
            rgba.extend_from_slice(&[
                (190 + tri(x, 9) / 7) as u8,
                (10 + tri(y, 11) / 5) as u8,
                (10 + tri(x + y, 5) / 5) as u8,
                255,
            ]);
        }
    }
    rgba
}

/// The wave fixture, saved under the name the journal helpers expect.
fn wave_photo(dir: &Path) -> PathBuf {
    let path = dir.join("gradient.png");
    image::RgbaImage::from_raw(WAVE_W, WAVE_H, wave_rgba())
        .unwrap()
        .save_with_format(&path, image::ImageFormat::Png)
        .unwrap();
    path
}

fn config_with_caption(
    photo: &Path,
    edits: Arc<dyn EditStore>,
    governor: MemoryGovernor,
    caption: &str,
) -> gallery::Config {
    let work = tempdir("work");
    let loader = Arc::new(
        ThumbLoader::open_with_governor(
            &work.join("thumbs"),
            gallery::THUMB_EDGE,
            governor.clone(),
        )
        .unwrap(),
    );
    gallery::Config {
        title: String::new(),
        entries: vec![Entry {
            path: photo.to_path_buf(),
            caption: caption.to_owned(),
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
            governor,
            source: Arc::from(fotella_image::display::platform_source()),
            gpu: Err("the test opens no GPU device".to_string()),
        }),
    }
}

fn save_v3(photo: &Path, ops: impl IntoIterator<Item = Op>) -> SidecarEdits {
    let edits = SidecarEdits::with_governor(governor());
    let record = FinalCropStack::from_ops(ops).unwrap();
    edits.save_record(photo, &StackRecord::V3(record)).unwrap();
    edits
}

fn save_v2(photo: &Path, ops: impl IntoIterator<Item = Op>) -> SidecarEdits {
    let edits = SidecarEdits::with_governor(governor());
    let record = FloatStack::from_ops(ops).unwrap();
    edits.save_record(photo, &StackRecord::V2(record)).unwrap();
    edits
}

fn save_v1(photo: &Path, ops: impl IntoIterator<Item = Op>) -> SidecarEdits {
    let edits = SidecarEdits::with_governor(governor());
    edits
        .save(photo, &EditStack::from_ops(ops).unwrap())
        .unwrap();
    edits
}

fn sidecar_path(dir: &Path) -> PathBuf {
    dir.join(fotella_app::sidecar::FOTELLA_SIDECAR)
}

fn read_sidecar(dir: &Path) -> String {
    std::fs::read_to_string(sidecar_path(dir)).unwrap()
}

fn section_lines(text: &str, header: &str) -> Vec<String> {
    text.lines()
        .skip_while(|line| *line != header)
        .skip(1)
        .take_while(|line| !line.starts_with('['))
        .map(str::to_owned)
        .collect()
}

fn journal_len(dir: &Path) -> usize {
    section_lines(&read_sidecar(dir), UNDO_HEADER).len()
}

/// Put `line` into the undo section, creating the section when absent.
fn inject_undo_line(dir: &Path, line: &str) {
    let text = read_sidecar(dir);
    let out = if text.contains(UNDO_HEADER) {
        text.replacen(UNDO_HEADER, &format!("{UNDO_HEADER}\n{line}"), 1)
    } else {
        format!("{}\n{UNDO_HEADER}\n{line}\n", text.trim_end())
    };
    std::fs::write(sidecar_path(dir), out).unwrap();
}

fn rewrite_sidecar(dir: &Path, from: &str, to: &str) {
    let text = read_sidecar(dir);
    assert!(text.contains(from), "{from:?} not in {text}");
    std::fs::write(sidecar_path(dir), text.replace(from, to)).unwrap();
}

fn harness_for(photo: &Path, edits: SidecarEdits) -> Harness {
    Harness::new(config_with_caption(photo, Arc::new(edits), governor(), ""))
}

fn open_flushed(photo: &Path, edits: SidecarEdits) -> Harness {
    let mut harness = harness_for(photo, edits);
    harness.open(0);
    harness.flush_render().unwrap();
    harness
}

fn library_for(photo: &Path, edits: SidecarEdits) -> Harness {
    let mut harness = Harness::new(config_with_caption(
        photo,
        Arc::new(edits),
        governor(),
        "Gradient",
    ));
    harness.select(0);
    harness
}

fn rect_a() -> CropRect {
    CropRect {
        x: 0.12,
        y: 0.10,
        w: 0.72,
        h: 0.76,
    }
}

/// The Crop plus Straighten ops a stored value in the wrong frame would show on.
fn base_ops() -> Vec<Op> {
    vec![Op::Crop(rect_a()), Op::Straighten(2.5)]
}

fn v3_of(record: StackRecord) -> FinalCropStack {
    match record {
        StackRecord::V3(stack) => stack,
        StackRecord::V2(_) => panic!("expected a V3 record, found V2"),
        StackRecord::V1(_) => panic!("expected a V3 record, found V1"),
    }
}

fn text_of(harness: &Harness) -> Option<TextBox> {
    match v3_of(harness.saved_record().unwrap()).get(OpKind::Text) {
        Some(Op::Text(t)) => Some(t),
        _ => None,
    }
}

fn red_of(harness: &Harness) -> Option<RedEye> {
    match v3_of(harness.saved_record().unwrap()).get(OpKind::RedEye) {
        Some(Op::RedEye(r)) => Some(r),
        _ => None,
    }
}

fn regions_of(harness: &Harness) -> Vec<[f32; 4]> {
    red_of(harness)
        .map(|r| r.regions().to_vec())
        .unwrap_or_default()
}

fn line_starting(text: &str, prefix: &str) -> Option<String> {
    text.lines()
        .find(|l| l.starts_with(prefix))
        .map(str::to_owned)
}

/// A fresh store and harness over the same photo, as after a restart.
fn fresh_reopen(photo: &Path) -> Harness {
    open_flushed(photo, SidecarEdits::with_governor(governor()))
}

// ---------------------------------------------------------------- Q16 text

#[test]
fn q16_text_round_trips_byte_identical_on_a_crop_and_straighten_v3() {
    let dir = tempdir("q16-text");
    let photo = wave_photo(&dir);
    let fixture = read_after(&dir, &photo);
    let crop_line = line_starting(&fixture, "crop=").expect("the fixture writes a crop line");

    let mut harness = open_flushed(&photo, save_v3(&photo, base_ops()));
    harness.type_text("Hi");
    harness.place_text(0.25, 0.75);
    harness.flush_render().unwrap();

    let saved = text_of(&harness).expect("the text is stored");
    assert_eq!(saved.text(), "Hi");
    assert_eq!(saved.position(), [0.25, 0.75]);
    let bytes = read_sidecar(&dir);
    assert!(
        line_starting(&bytes, "text=").is_some(),
        "the edit section carries a text line: {bytes}"
    );
    assert_eq!(line_starting(&bytes, "crop="), Some(crop_line.clone()));
    drop(harness);

    let reopened = fresh_reopen(&photo);
    assert!(matches!(
        reopened.saved_record().unwrap(),
        StackRecord::V3(_)
    ));
    assert_eq!(text_of(&reopened), Some(saved.clone()));
    assert_eq!(text_of(&reopened).unwrap().position(), [0.25, 0.75]);
    assert_eq!(read_sidecar(&dir), bytes, "reopen rewrote the sidecar");
    assert_eq!(line_starting(&read_sidecar(&dir), "crop="), Some(crop_line));
}

/// The sidecar of a fixture, read once it is on disk.
fn read_after(dir: &Path, photo: &Path) -> String {
    let _keep = save_v3(photo, base_ops());
    read_sidecar(dir)
}

#[test]
fn q16_text_undo_is_one_step_and_redo_restores_the_position() {
    let dir = tempdir("q16-text-undo");
    let photo = wave_photo(&dir);
    let mut harness = open_flushed(&photo, save_v3(&photo, base_ops()));
    let (crop, straighten) = {
        let s = v3_of(harness.saved_record().unwrap());
        (s.get(OpKind::Crop), s.get(OpKind::Straighten))
    };
    harness.type_text("Hi");
    let typed = text_of(&harness).expect("typing stores the text");
    let typed_journal = journal_len(&dir);
    harness.place_text(0.25, 0.75);
    assert_eq!(text_of(&harness).unwrap().position(), [0.25, 0.75]);
    let placed_journal = journal_len(&dir);
    assert_eq!(placed_journal, typed_journal + 1, "placement is one entry");

    harness.undo_edit();
    assert_eq!(text_of(&harness), Some(typed.clone()));
    assert_eq!(journal_len(&dir), placed_journal - 1);
    let s = v3_of(harness.saved_record().unwrap());
    assert_eq!(s.get(OpKind::Crop), crop);
    assert_eq!(s.get(OpKind::Straighten), straighten);

    harness.redo_edit();
    assert_eq!(text_of(&harness).unwrap().position(), [0.25, 0.75]);
    assert_eq!(journal_len(&dir), placed_journal);

    let dir = tempdir("q16-text-undo-typed");
    let photo = wave_photo(&dir);
    let mut harness = open_flushed(&photo, save_v3(&photo, base_ops()));
    harness.type_text("Hi");
    assert!(text_of(&harness).is_some());
    harness.undo_edit();
    assert_eq!(
        text_of(&harness),
        None,
        "one undo after typing removes the text entirely"
    );
}

// ------------------------------------------------------------ Q16 red-eye

#[test]
fn q16_red_eye_round_trips_byte_identical_on_a_crop_and_straighten_v3() {
    let dir = tempdir("q16-red");
    let photo = wave_photo(&dir);
    let crop_line = line_starting(&read_after(&dir, &photo), "crop=").unwrap();

    let mut harness = open_flushed(&photo, save_v3(&photo, base_ops()));
    harness.drag_red_eye((0.25, 0.25), (0.5, 0.5));
    harness.flush_render().unwrap();
    let regions = regions_of(&harness);
    assert_eq!(regions, vec![[0.25, 0.25, 0.25, 0.25]]);
    let bytes = read_sidecar(&dir);
    assert_eq!(line_starting(&bytes, "crop="), Some(crop_line));
    drop(harness);

    let reopened = fresh_reopen(&photo);
    assert!(matches!(
        reopened.saved_record().unwrap(),
        StackRecord::V3(_)
    ));
    assert_eq!(regions_of(&reopened), regions);
    assert_eq!(read_sidecar(&dir), bytes, "reopen rewrote the sidecar");
}

#[test]
fn q16_red_eye_undo_removes_the_region_and_a_second_drag_adds_a_second() {
    let dir = tempdir("q16-red-undo");
    let photo = wave_photo(&dir);
    let mut harness = open_flushed(&photo, save_v3(&photo, base_ops()));
    let before = journal_len(&dir);
    harness.drag_red_eye((0.25, 0.25), (0.5, 0.5));
    let first = regions_of(&harness);
    assert_eq!(first.len(), 1);
    assert_eq!(journal_len(&dir), before + 1);

    harness.undo_edit();
    assert!(regions_of(&harness).is_empty(), "undo removes the region");
    assert_eq!(journal_len(&dir), before);
    harness.redo_edit();
    assert_eq!(regions_of(&harness), first);
    assert_eq!(journal_len(&dir), before + 1);

    harness.drag_red_eye((0.6, 0.6), (0.8, 0.9));
    let both = regions_of(&harness);
    assert_eq!(both.len(), 2);
    assert_eq!(both[0], first[0]);
    harness.undo_edit();
    assert_eq!(regions_of(&harness), first, "undo removes only the second");
}

// --------------------------------------------------- Q16 pixel and frame

/// `(L-infinity, MAE)` over R, G and B, alpha excluded.
fn rgb_distance(actual: &[u8], expected: &[u8]) -> (u8, f64) {
    assert_eq!(actual.len(), expected.len());
    let (mut linf, mut sum) = (0u8, 0u64);
    for (a, e) in actual
        .as_chunks::<4>()
        .0
        .iter()
        .zip(expected.as_chunks::<4>().0)
    {
        for c in 0..3 {
            let d = a[c].abs_diff(e[c]);
            linf = linf.max(d);
            sum += u64::from(d);
        }
    }
    (linf, sum as f64 / (actual.len() / 4 * 3) as f64)
}

fn passes(actual: &[u8], expected: &[u8]) -> bool {
    let (linf, mae) = rgb_distance(actual, expected);
    linf <= 1 && mae <= 0.02
}

/// MAE over R, G and B inside the half-open pixel box.
fn box_mae(a: &[u8], b: &[u8], width: u32, (x0, y0, x1, y1): (u32, u32, u32, u32)) -> f64 {
    let (mut sum, mut n) = (0u64, 0u64);
    for y in y0..y1 {
        for x in x0..x1 {
            let at = (y as usize * width as usize + x as usize) * 4;
            for c in 0..3 {
                sum += u64::from(a[at + c].abs_diff(b[at + c]));
                n += 1;
            }
        }
    }
    sum as f64 / n.max(1) as f64
}

/// The inclusive box of pixels that differ in R, G or B.
fn changed_box(a: &[u8], b: &[u8], width: u32) -> Option<(u32, u32, u32, u32)> {
    let mut found: Option<(u32, u32, u32, u32)> = None;
    for (i, (pa, pb)) in a
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0)
        .enumerate()
    {
        if pa[..3] != pb[..3] {
            let (x, y) = (i as u32 % width, i as u32 / width);
            found = Some(match found {
                None => (x, y, x, y),
                Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
            });
        }
    }
    found
}

fn reference(record: &StackRecord, width: u32, height: u32, rgba: &[u8], id: u64) -> Vec<u8> {
    let source = LinearImage::from_srgb8(width, height, rgba).unwrap();
    render_linear_diagnostic(record, source, id)
        .unwrap()
        .to_srgb8()
}

fn pixel_check(name: &str, red: bool, text: bool) {
    let dir = tempdir(name);
    let photo = wave_photo(&dir);
    let mut harness = open_flushed(&photo, save_v3(&photo, base_ops()));
    if text {
        harness.type_text("Hi");
        harness.place_text(0.25, 0.75);
    }
    if red {
        harness.drag_red_eye((0.25, 0.25), (0.5, 0.5));
    }
    harness.flush_render().unwrap();

    let (w, h, actual) = harness.stage_pixels().expect("a rendered stage");
    let (pw, ph, proxy) = harness.stage_proxy().expect("a proxy");
    assert_eq!(
        (pw, ph),
        (WAVE_W, WAVE_H),
        "the proxy is 1:1 with the source"
    );
    assert_eq!(proxy, wave_rgba(), "the proxy is the source, unresampled");
    let id = harness.source_id().unwrap();
    let record = harness.saved_record().unwrap();
    let stack = v3_of(record.clone());
    assert_eq!(stack.get(OpKind::Text).is_some(), text);
    assert_eq!(stack.get(OpKind::RedEye).is_some(), red);

    let expected = reference(&record, pw, ph, &proxy, id);
    assert_eq!(actual.len(), expected.len(), "stage and reference sizes");
    assert_eq!(actual.len(), (w * h * 4) as usize);
    non_flat::assert_non_flat(&expected, w, h, 0.02);
    non_flat::assert_shift_fails(&expected, w, h, passes);
    let (linf, mae) = rgb_distance(&actual, &expected);
    eprintln!("{name}: stage {w}x{h} linf {linf} mae {mae:.6}");
    assert!(passes(&actual, &expected), "{name}: linf {linf} mae {mae}");

    // Paired positive control: the same record with one edit removed.
    let mut removals = Vec::new();
    if red {
        removals.push(OpKind::RedEye);
    }
    if text {
        removals.push(OpKind::Text);
    }
    for removed in removals {
        let mut ops = base_ops();
        for kind in [OpKind::RedEye, OpKind::Text] {
            if kind != removed {
                ops.extend(stack.get(kind));
            }
        }
        let control_record = StackRecord::V3(FinalCropStack::from_ops(ops).unwrap());
        let control = reference(&control_record, pw, ph, &proxy, id);
        assert!(
            !passes(&actual, &control),
            "{name}: the state without {removed:?} must fail the oracle"
        );
        let region = match removed {
            OpKind::RedEye => {
                let r = red_of(&harness).unwrap().regions()[0];
                (
                    (r[0] * w as f32).floor() as u32,
                    (r[1] * h as f32).floor() as u32,
                    ((r[0] + r[2]) * w as f32).ceil() as u32,
                    ((r[1] + r[3]) * h as f32).ceil() as u32,
                )
            }
            _ => {
                let (x0, y0, x1, y1) = changed_box(&expected, &control, w).expect("text drew");
                (x0, y0, x1 + 1, y1 + 1)
            }
        };
        let local = box_mae(&actual, &control, w, region);
        let (clinf, cmae) = rgb_distance(&actual, &control);
        eprintln!(
            "{name}: control without {removed:?}: linf {clinf} global mae {cmae:.4} local mae {local:.3} box {region:?}"
        );
        assert!(
            local >= 12.0,
            "{name}: local MAE {local} without {removed:?}, box {region:?}"
        );
    }
}

#[test]
fn q16_text_matches_the_tier_2_reference_and_its_control_fails() {
    pixel_check("q16-px-text", false, true);
}

#[test]
fn q16_red_eye_matches_the_tier_2_reference_and_its_control_fails() {
    pixel_check("q16-px-red", true, false);
}

#[test]
fn q16_text_and_red_eye_together_match_the_tier_2_reference() {
    pixel_check("q16-px-both", true, true);
}

/// The stage with the edit applied, against the stage from the same flow before.
fn stage_before_after(
    name: &str,
    edit: impl FnOnce(&mut Harness),
) -> (u32, u32, Vec<u8>, Vec<u8>, Harness) {
    let dir = tempdir(name);
    let photo = wave_photo(&dir);
    let mut harness = open_flushed(&photo, save_v3(&photo, base_ops()));
    let (w, h, before) = harness.stage_pixels().unwrap();
    edit(&mut harness);
    harness.flush_render().unwrap();
    let (w2, h2, after) = harness.stage_pixels().unwrap();
    assert_eq!((w, h), (w2, h2));
    (w, h, before, after, harness)
}

#[test]
fn q16_red_eye_changes_only_pixels_inside_the_region_box() {
    let (w, h, before, after, _harness) = stage_before_after("q16-frame-red", |hn| {
        hn.drag_red_eye((0.25, 0.25), (0.5, 0.5));
    });
    // The box comes from the literal drag fractions, never from the stored value.
    let (x0, x1) = (0.25 * w as f32 - 1.0, 0.5 * w as f32 + 1.0);
    let (y0, y1) = (0.25 * h as f32 - 1.0, 0.5 * h as f32 + 1.0);
    let (mut changed, mut outside) = (0u32, 0u32);
    for (i, (a, b)) in before
        .as_chunks::<4>()
        .0
        .iter()
        .zip(after.as_chunks::<4>().0)
        .enumerate()
    {
        if a[..3] != b[..3] {
            changed += 1;
            let (x, y) = ((i as u32 % w) as f32, (i as u32 / w) as f32);
            if x < x0 || x > x1 || y < y0 || y > y1 {
                outside += 1;
            }
        }
    }
    eprintln!("red frame: stage {w}x{h} changed {changed} outside {outside}");
    assert!(changed > 0, "the red-eye edit changed no pixel");
    assert_eq!(outside, 0, "{outside} changed pixels lie outside the box");
}

#[test]
fn q16_text_lands_around_the_placed_fraction_of_the_final_frame() {
    let (w, h, before, after, _harness) = stage_before_after("q16-frame-text", |hn| {
        hn.type_text("Hi");
        hn.place_text(0.25, 0.75);
    });
    let (x0, y0, x1, y1) = changed_box(&before, &after, w).expect("the text changed pixels");
    let (cx, cy) = ((x0 + x1 + 1) as f32 / 2.0, (y0 + y1 + 1) as f32 / 2.0);
    eprintln!("text frame: stage {w}x{h} box ({x0},{y0})-({x1},{y1}) centre ({cx},{cy})");
    assert!(
        (cx - 0.25 * w as f32).abs() <= 0.1 * w as f32,
        "centre x {cx} of {w}"
    );
    assert!(
        (cy - 0.75 * h as f32).abs() <= 0.1 * h as f32,
        "centre y {cy} of {h}"
    );
}

// ------------------------------------------------------------- Q16 gating

fn assert_tools_inert(dir: &Path, harness: &mut Harness, what: &str) {
    let opened = harness.tools_that_open();
    assert!(
        !opened.contains(&"text") && !opened.contains(&"red-eye"),
        "{what}: {opened:?}"
    );
    let before = read_sidecar(dir);
    harness.type_text("Hi");
    harness.place_text(0.25, 0.75);
    harness.drag_red_eye((0.25, 0.25), (0.5, 0.5));
    assert_eq!(read_sidecar(dir), before, "{what}: bytes changed");
}

#[test]
fn q16_v2_and_flagged_v3_keep_text_and_red_eye_off() {
    let dir = tempdir("q16-v2");
    let photo = wave_photo(&dir);
    let mut harness = open_flushed(&photo, save_v2(&photo, [Op::Exposure(0.25)]));
    assert_tools_inert(&dir, &mut harness, "v2");

    let dir = tempdir("q16-flagged-v3");
    let photo = wave_photo(&dir);
    let edits = save_v3(&photo, base_ops());
    inject_undo_line(&dir, MALFORMED);
    let mut harness = open_flushed(&photo, edits);
    assert!(
        harness.tools_that_open().is_empty(),
        "a flagged V3 opens no tool"
    );
    assert_tools_inert(&dir, &mut harness, "flagged v3");
}

// ---------------------------------------------------------------- Q15

#[test]
fn q15_library_refuses_undo_redo_and_rotate_on_v2_and_v3() {
    for version in [2u32, 3] {
        let dir = tempdir("q15-version");
        let photo = photo(&dir);
        let edits = if version == 2 {
            save_v2(&photo, [Op::Exposure(0.5)])
        } else {
            save_v3(&photo, [Op::Exposure(0.5)])
        };
        let mut library = library_for(&photo, edits);
        assert_eq!(library.history_offered(), (true, true), "v{version}");
        assert!(library.rotate_offered(), "v{version}");
        let before = read_sidecar(&dir);

        library.undo_edit();
        assert_eq!(
            library.library_status(),
            format!(
                "Library undo is off for render version {version}. Open the photo to undo there"
            )
        );
        library.redo_edit();
        assert_eq!(
            library.library_status(),
            format!(
                "Library redo is off for render version {version}. Open the photo to redo there"
            )
        );
        library.rotate(RotateDir::Right);
        assert_eq!(
            library.library_status(),
            format!("Rotate is off for render version {version}. Nothing was changed")
        );
        assert_eq!(read_sidecar(&dir), before, "v{version}");
    }
}

fn three_actions(library: &mut Harness) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    library.undo_edit();
    out.push(("undo", library.library_status()));
    library.redo_edit();
    out.push(("redo", library.library_status()));
    library.rotate(RotateDir::Right);
    out.push(("rotate", library.library_status()));
    out
}

#[test]
fn q15_unreadable_edit_section_says_so_not_a_render_version() {
    let dir = tempdir("q15-unreadable-v1");
    let photo = photo(&dir);
    let edits = save_v1(&photo, [Op::Exposure(0.5)]);
    rewrite_sidecar(&dir, "exposure=0.5", "exposure=banana");
    let mut library = library_for(&photo, edits);
    let before = read_sidecar(&dir);
    for (verb, status) in three_actions(&mut library) {
        assert!(
            status.contains("could not read this photo's edits"),
            "{verb}: {status}"
        );
        assert!(!status.contains("render version"), "{verb}: {status}");
    }
    assert_eq!(read_sidecar(&dir), before);

    let dir = tempdir("q15-unreadable-v3");
    let photo = photo_in(&dir);
    let edits = save_v3(&photo, [Op::Exposure(0.25)]);
    rewrite_sidecar(&dir, "exposure=0.25", "exposure=banana");
    let mut library = library_for(&photo, edits);
    let before = read_sidecar(&dir);
    for (verb, status) in three_actions(&mut library) {
        assert!(
            status.contains("could not read this photo's edits"),
            "v3 {verb}: {status}"
        );
        assert!(!status.contains("render version"), "v3 {verb}: {status}");
    }
    assert_eq!(read_sidecar(&dir), before);
}

fn photo_in(dir: &Path) -> PathBuf {
    photo(dir)
}

#[test]
fn q15_malformed_journal_says_journal_for_v1_and_v3() {
    for (name, v3) in [("q15-journal-v1", false), ("q15-journal-v3", true)] {
        let dir = tempdir(name);
        let photo = photo(&dir);
        let edits = if v3 {
            save_v3(&photo, [Op::Exposure(0.25)])
        } else {
            save_v1(&photo, [Op::Exposure(0.5)])
        };
        inject_undo_line(&dir, MALFORMED);
        let mut library = library_for(&photo, edits);
        let before = read_sidecar(&dir);
        for (verb, status) in three_actions(&mut library) {
            assert!(
                status.starts_with(&format!(
                    "Could not {verb}: this photo's undo journal could not be read"
                )),
                "{name} {verb}: {status}"
            );
            assert!(status.contains("journal"), "{name} {verb}: {status}");
            assert!(
                !status.contains("render version"),
                "{name} {verb}: {status}"
            );
        }
        assert_eq!(read_sidecar(&dir), before, "{name}");
    }
}

#[test]
fn q15_disagreement_between_pick_and_disk_gives_neither_version_text() {
    let dir = tempdir("q15-disagree");
    let photo = photo(&dir);
    let edits = save_v3(&photo, [Op::Exposure(0.25)]);
    let mut library = library_for(&photo, edits);

    let clean = tempdir("q15-disagree-clean");
    let clean_photo = photo_in(&clean);
    let _ = save_v1(&clean_photo, [Op::Exposure(0.5)]);
    std::fs::copy(sidecar_path(&clean), sidecar_path(&dir)).unwrap();
    let rewritten = read_sidecar(&dir);

    library.undo_edit();
    let status = library.library_status();
    assert!(status.starts_with("Could not undo: "), "{status}");
    assert!(!status.contains("render version"), "{status}");
    assert!(!status.contains("Library undo"), "{status}");
    assert_eq!(
        read_sidecar(&dir),
        rewritten,
        "the rewritten file is unchanged"
    );
}

#[test]
fn q15_control_ordinary_v1_still_undoes_redoes_and_rotates() {
    let dir = tempdir("q15-control");
    let photo = photo(&dir);
    let mut stack = EditStack::default();
    stack.set(Op::Exposure(0.5)).unwrap();
    let edits = SidecarEdits::with_governor(governor());
    edits.save(&photo, &stack).unwrap();
    let mut library = library_for(&photo, edits);
    assert_eq!(library.history_offered(), (true, false));
    assert!(library.rotate_offered());

    let start = read_sidecar(&dir);
    library.undo_edit();
    assert_eq!(library.library_status(), "Undid exposure on Gradient");
    let undone = read_sidecar(&dir);
    assert_ne!(undone, start);
    library.redo_edit();
    assert_eq!(library.library_status(), "Redid exposure on Gradient");
    assert_eq!(read_sidecar(&dir), start);
    library.rotate(RotateDir::Right);
    assert_ne!(read_sidecar(&dir), start, "rotate changed the sidecar");
}

// ---------------------------------------------------------------- reset

fn exposure_of(record: &StackRecord) -> Option<Op> {
    match record {
        StackRecord::V1(s) => s.get(OpKind::Exposure),
        StackRecord::V2(s) => s.get(OpKind::Exposure),
        StackRecord::V3(s) => s.get(OpKind::Exposure),
    }
}

fn assert_reset_refused(dir: &Path, harness: &mut Harness, kind: OpKind, what: &str) {
    let before = read_sidecar(dir);
    let record_before = harness.saved_record().unwrap();
    harness.reset_edit(kind);
    assert_eq!(read_sidecar(dir), before, "{what}: bytes changed");
    assert!(!harness.is_dirty(), "{what}: dirty");
    let record_after = harness.saved_record().unwrap();
    assert_eq!(
        exposure_of(&record_after),
        exposure_of(&record_before),
        "{what}: exposure"
    );
}

#[test]
fn reset_on_flagged_v1_v2_and_v3_changes_nothing() {
    let dir = tempdir("reset-v1");
    let photo = photo(&dir);
    let edits = save_v1(&photo, [Op::Exposure(0.5)]);
    inject_undo_line(&dir, MALFORMED);
    let mut harness = open_flushed(&photo, edits);
    assert_reset_refused(&dir, &mut harness, OpKind::Exposure, "flagged v1");

    let dir = tempdir("reset-v3");
    let photo = photo_in(&dir);
    let edits = save_v3(&photo, [Op::Exposure(0.5)]);
    inject_undo_line(&dir, MALFORMED);
    let mut harness = open_flushed(&photo, edits);
    assert_reset_refused(&dir, &mut harness, OpKind::Exposure, "flagged v3");

    let dir = tempdir("reset-v2");
    let photo = photo_in(&dir);
    let edits = save_v2(&photo, [Op::Exposure(0.5)]);
    inject_undo_line(&dir, MALFORMED);
    let mut harness = open_flushed(&photo, edits);
    assert_reset_refused(&dir, &mut harness, OpKind::Exposure, "flagged v2");
}

#[test]
fn reset_of_red_eye_and_text_on_a_flagged_v3_changes_nothing() {
    let dir = tempdir("reset-tools");
    let photo = photo(&dir);
    let red = RedEye::new(1.0, &[[0.25, 0.25, 0.25, 0.25]]).unwrap();
    let text = TextBox::new("Hi", TextBox::DEFAULT_FAMILY).unwrap();
    let mut ops = base_ops();
    ops.extend([Op::Exposure(0.5), Op::RedEye(red), Op::Text(text)]);
    let edits = save_v3(&photo, ops);
    inject_undo_line(&dir, MALFORMED);
    let mut harness = open_flushed(&photo, edits);
    for kind in [OpKind::RedEye, OpKind::Text] {
        assert_reset_refused(&dir, &mut harness, kind, &format!("flagged v3 {kind:?}"));
        let stack = v3_of(harness.saved_record().unwrap());
        assert!(stack.get(kind).is_some(), "{kind:?} survives the reset");
    }
}
