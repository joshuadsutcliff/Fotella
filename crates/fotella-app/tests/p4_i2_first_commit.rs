//! Focused falsifiers for the first P4-I2 commit.
//!
//! These fixtures enter through the real sidecar store. V3 records are built
//! with `FinalCropStack::from_ops`; `set` is used only where the test needs a
//! durable undo step. This file intentionally never calls `migrate_final_crop`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use fotella_app::edits::SidecarEdits;
use fotella_app::thumbs::ThumbLoader;
use fotella_core::MemoryGovernor;
use fotella_edit::{
    CropRect, EditStack, FinalCropStack, FloatStack, Op, OpKind, Patch, RetouchStack, StackRecord,
};
use fotella_ui::edit::{EditStore, RotateDir};
use fotella_ui::gallery::{self, Entry, Harness};

#[path = "../../fotella-edit/tests/support/non_flat.rs"]
mod non_flat;

fn governor() -> MemoryGovernor {
    fotella_core::PerformanceSettings::default()
        .memory_governor()
        .expect("default performance settings provide a governor")
}

fn tempdir(name: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("fotella-p4-i2-{name}-{n}-{}", std::process::id()));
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

fn config(photo: &Path, edits: Arc<dyn EditStore>, governor: MemoryGovernor) -> gallery::Config {
    config_with_caption(photo, edits, governor, "")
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

fn save_v3_with_history(photo: &Path) -> SidecarEdits {
    let edits = SidecarEdits::with_governor(governor());
    let mut record = FinalCropStack::from_ops([Op::Crop(CropRect {
        x: 0.12,
        y: 0.10,
        w: 0.72,
        h: 0.76,
    })])
    .unwrap();
    record.set(Op::Straighten(2.5)).unwrap();
    edits.save_record(photo, &StackRecord::V3(record)).unwrap();
    edits
}

#[test]
fn q14_open_flush_completes_a_v3_stage_render() {
    let dir = tempdir("q14");
    let photo = photo(&dir);
    let edits = save_v3(&photo, [Op::Exposure(0.25)]);
    let mut harness = Harness::new(config(&photo, Arc::new(edits), governor()));

    harness.open(0);
    harness.flush_render().unwrap();
    assert!(harness.base_is_populated());
    assert!(harness.stage_rendered());
    assert!(harness.record_is_v3_editable());
}

#[test]
fn section_6_straighten_keeps_the_v3_crop_line_and_journals_only_straighten() {
    let dir = tempdir("crop-frame");
    let photo = photo(&dir);
    let edits = save_v3_with_history(&photo);
    let before = std::fs::read_to_string(dir.join(fotella_app::sidecar::FOTELLA_SIDECAR)).unwrap();
    let crop_line = before
        .lines()
        .find(|line| line.starts_with("crop="))
        .expect("V3 fixture writes a crop line")
        .to_owned();

    let store: Arc<dyn EditStore> = Arc::new(edits);
    let mut harness = Harness::new(config(&photo, store, governor()));
    harness.open(0);
    harness.flush_render().unwrap();
    harness.set_straighten(7.5);

    let after = std::fs::read_to_string(dir.join(fotella_app::sidecar::FOTELLA_SIDECAR)).unwrap();
    let after_crop_line = after
        .lines()
        .find(|line| line.starts_with("crop="))
        .expect("saved V3 fixture keeps a crop line");
    assert_eq!(after_crop_line, crop_line);
    let undo = section_lines(&after, "[fotella.undo:gradient.png]");
    assert!(
        undo.iter().any(|line| line == "1=straighten:7.5:2.5"),
        "the new journal entry is exactly Straighten: {undo:?}"
    );
    assert!(
        undo.iter().all(|line| !line.contains("crop")),
        "Straighten must not journal a crop rewrite: {undo:?}"
    );

    let record = harness.saved_record().unwrap();
    let StackRecord::V3(stack) = record else {
        panic!("Straighten must remain a V3 record")
    };
    assert_eq!(stack.get(OpKind::Straighten), Some(Op::Straighten(7.5)));
    assert_eq!(
        stack.get(OpKind::Crop),
        Some(Op::Crop(CropRect {
            x: 0.12,
            y: 0.10,
            w: 0.72,
            h: 0.76,
        }))
    );
    assert!(harness
        .status()
        .contains("crop stays in the straightened frame"));

    harness.undo_edit();
    let undone = std::fs::read_to_string(dir.join(fotella_app::sidecar::FOTELLA_SIDECAR)).unwrap();
    let undone_crop = undone
        .lines()
        .find(|line| line.starts_with("crop="))
        .expect("the crop line survives the undo");
    assert_eq!(undone_crop, crop_line);
    let Ok(StackRecord::V3(stack)) = harness.saved_record() else {
        panic!("undo must keep a V3 record")
    };
    assert_eq!(stack.get(OpKind::Straighten), Some(Op::Straighten(2.5)));
}

#[test]
fn section_6_no_stored_crop_means_no_crop_announcement() {
    let dir = tempdir("no-crop");
    let photo = photo(&dir);
    let edits = save_v3(&photo, [Op::Exposure(0.25)]);
    let mut harness = Harness::new(config(&photo, Arc::new(edits), governor()));
    harness.open(0);
    harness.flush_render().unwrap();
    harness.set_straighten(7.5);
    assert!(harness.record_is_v3_editable());
    assert!(!harness.status().contains("crop"), "{}", harness.status());
}

#[test]
fn q10_fresh_v3_and_v3_from_ops_have_no_undo_step() {
    for (name, ops) in [("fresh", Vec::new()), ("from-ops", vec![Op::Exposure(0.5)])] {
        let dir = tempdir(name);
        let photo = photo(&dir);
        let edits = save_v3(&photo, ops);
        let store: Arc<dyn EditStore> = Arc::new(edits);
        let mut harness = Harness::new(config(&photo, store, governor()));
        harness.open(0);
        assert!(harness.record_is_v3_editable());
        harness.undo_edit();
        assert!(
            harness.status().contains("Nothing to undo"),
            "{}",
            harness.status()
        );
    }
}

#[test]
fn q14_v2_flush_and_v3_reopen_keep_the_record_version() {
    let dir = tempdir("v2-v3");
    let photo = photo(&dir);
    let edits = SidecarEdits::with_governor(governor());
    let v2 = FloatStack::from_ops([Op::Exposure(0.25)]).unwrap();
    edits.save_record(&photo, &StackRecord::V2(v2)).unwrap();
    let store: Arc<dyn EditStore> = Arc::new(edits);
    let mut harness = Harness::new(config(&photo, store, governor()));
    harness.open(0);
    harness.flush_render().unwrap();
    assert!(harness.base_is_populated());
    assert!(harness.stage_rendered());
    assert!(harness.record_is_v2_editable());
    harness.reopen();
    harness.flush_render().unwrap();
    assert!(harness.base_is_populated());
    assert!(harness.stage_rendered());
    assert!(harness.record_is_v2_editable());
}

#[test]
fn section_5_grouped_history_reports_the_whole_step() {
    let dir = tempdir("group-status");
    let photo = photo(&dir);
    let edits = SidecarEdits::with_governor(governor());
    let mut record = FinalCropStack::from_ops(std::iter::empty::<Op>()).unwrap();
    record
        .set_group([Op::Exposure(0.5), Op::Straighten(3.0)])
        .unwrap();
    edits.save_record(&photo, &StackRecord::V3(record)).unwrap();

    let store: Arc<dyn EditStore> = Arc::new(edits);
    let mut harness = Harness::new(config(&photo, store, governor()));
    harness.open(0);
    harness.undo_edit();
    assert!(
        harness.status().contains("Undid 2 edits"),
        "{}",
        harness.status()
    );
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

/// Put `line` into the undo section, creating the section when absent.
fn inject_undo_line(dir: &Path, line: &str) {
    let header = "[fotella.undo:gradient.png]";
    let text = read_sidecar(dir);
    let out = if text.contains(header) {
        text.replacen(header, &format!("{header}\n{line}"), 1)
    } else {
        format!("{}\n{header}\n{line}\n", text.trim_end())
    };
    std::fs::write(sidecar_path(dir), out).unwrap();
}

fn rewrite_sidecar(dir: &Path, from: &str, to: &str) {
    let text = read_sidecar(dir);
    assert!(text.contains(from), "{from:?} not in {text}");
    std::fs::write(sidecar_path(dir), text.replace(from, to)).unwrap();
}

fn save_v1(photo: &Path, ops: impl IntoIterator<Item = Op>) -> SidecarEdits {
    let edits = SidecarEdits::with_governor(governor());
    edits
        .save(photo, &EditStack::from_ops(ops).unwrap())
        .unwrap();
    edits
}

fn harness_for(photo: &Path, edits: SidecarEdits) -> Harness {
    Harness::new(config(photo, Arc::new(edits), governor()))
}

fn open_flushed(photo: &Path, edits: SidecarEdits) -> Harness {
    let mut harness = harness_for(photo, edits);
    harness.open(0);
    harness.flush_render().unwrap();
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

#[test]
fn section_6_crop_tool_frame_drops_the_crop_and_keeps_straighten() {
    let hash_of = |name: &str, ops: Vec<Op>, tool: bool| {
        let dir = tempdir(name);
        let photo = photo(&dir);
        let mut harness = open_flushed(&photo, save_v3(&photo, ops));
        if tool {
            harness.open_crop_tool();
            assert_eq!(harness.crop_rect(), Some(rect_a()));
            harness.flush_render().unwrap();
        }
        harness.stage_hash().expect("a rendered stage")
    };
    let tool = hash_of(
        "frame-tool",
        vec![Op::Crop(rect_a()), Op::Straighten(2.5)],
        true,
    );
    let straighten_only = hash_of("frame-straighten", vec![Op::Straighten(2.5)], false);
    let empty = hash_of("frame-empty", vec![], false);
    assert_eq!(tool, straighten_only, "tool frame is the uncropped frame");
    assert_ne!(tool, empty, "positive control: Straighten changes pixels");
}

#[test]
fn q14_second_render_after_an_edit_completes_and_changes_the_stage() {
    let dir = tempdir("q14-second");
    let photo = photo(&dir);
    let mut harness = open_flushed(&photo, save_v3(&photo, [Op::Exposure(0.25)]));
    let first = harness.stage_hash().unwrap();
    harness.set_straighten(7.5);
    harness.flush_render().unwrap();
    assert_ne!(harness.stage_hash().unwrap(), first);

    let dir = tempdir("q14-exposure");
    let photo = photo_at(&dir);
    let mut harness = open_flushed(&photo, save_v3(&photo, [Op::Exposure(0.25)]));
    let first = harness.stage_hash().unwrap();
    harness.set_exposure(1.5);
    harness.flush_render().unwrap();
    assert_ne!(harness.stage_hash().unwrap(), first);

    let mut closed = Harness::new(config(
        &photo,
        Arc::new(SidecarEdits::with_governor(governor())),
        governor(),
    ));
    assert!(closed.flush_render().is_err());
}

fn photo_at(dir: &Path) -> PathBuf {
    photo(dir)
}

const MALFORMED: &str = "0=@future:a:b";

fn unedited_hash(name: &str) -> u64 {
    let dir = tempdir(name);
    let photo = photo(&dir);
    let mut harness = harness_for(&photo, SidecarEdits::with_governor(governor()));
    harness.open(0);
    harness.flush_render().unwrap();
    harness.stage_hash().unwrap()
}

fn check_fixture_is_non_flat() {
    let image = gradient();
    non_flat::assert_non_flat(image.as_raw(), 64, 48, 0.02);
}

#[test]
fn q19_v1_malformed_journal_shows_edits_and_refuses_editing() {
    check_fixture_is_non_flat();
    let dir = tempdir("q19a");
    let photo = photo(&dir);
    let edits = save_v1(&photo, [Op::Exposure(0.5)]);
    inject_undo_line(&dir, MALFORMED);
    let mut harness = open_flushed(&photo, edits);

    let clean_dir = tempdir("q19a-clean");
    let clean_photo = photo_at(&clean_dir);
    let clean = open_flushed(&clean_photo, save_v1(&clean_photo, [Op::Exposure(0.5)]));

    let hash = harness.stage_hash().unwrap();
    assert_eq!(hash, clean.stage_hash().unwrap());
    assert_ne!(hash, unedited_hash("q19a-unedited"));
    assert!(harness.status().contains("journal"), "{}", harness.status());
    assert_eq!(harness.history_offered(), (false, false));
    let before = read_sidecar(&dir);
    harness.rotate(RotateDir::Right);
    harness.set_exposure(1.0);
    assert_eq!(read_sidecar(&dir), before);
    assert!(harness.tools_that_open().is_empty());
}

#[test]
fn q19_v3_malformed_journal_is_a_journal_refusal_not_a_version_note() {
    check_fixture_is_non_flat();
    let dir = tempdir("q19b");
    let photo = photo(&dir);
    let edits = save_v3(&photo, [Op::Exposure(0.25)]);
    inject_undo_line(&dir, MALFORMED);
    let mut harness = open_flushed(&photo, edits);
    let status = harness.status();
    assert!(status.contains("journal"), "{status}");
    assert!(!status.contains("render version"), "{status}");
    assert!(harness.stage_rendered());
    assert!(harness.tools_that_open().is_empty());
}

#[test]
fn q19_v3_with_a_retouch_op_names_the_render_version_gap() {
    check_fixture_is_non_flat();
    let dir = tempdir("q19c");
    let photo = photo(&dir);
    let edits = SidecarEdits::with_governor(governor());
    let patch = Patch::new([0.3, 0.3], [0.6, 0.6], 0.05, 0.5, 1.0).unwrap();
    let retouch = Op::Retouch(RetouchStack::from_patches(vec![patch]).unwrap());
    let record = FloatStack::from_ops([retouch]).unwrap();
    edits.save_record(&photo, &StackRecord::V2(record)).unwrap();
    rewrite_sidecar(&dir, "schema_version=2", "schema_version=3");
    rewrite_sidecar(&dir, "render_version=2", "render_version=3");
    let harness = open_flushed(&photo, edits);
    let status = harness.status();
    assert!(
        status.contains("is not available in render version"),
        "{status}"
    );
    assert!(status.contains("unedited photo"), "{status}");
}

#[test]
fn q19_unreadable_edit_section_shows_the_unedited_photo() {
    check_fixture_is_non_flat();
    let dir = tempdir("q19d");
    let photo = photo(&dir);
    let edits = save_v1(&photo, [Op::Exposure(0.5)]);
    rewrite_sidecar(&dir, "exposure=0.5", "exposure=banana");
    let mut harness = open_flushed(&photo, edits);
    let status = harness.status();
    assert!(status.contains("unedited photo"), "{status}");
    assert!(!status.contains("render version"), "{status}");
    assert_eq!(
        harness.stage_hash().unwrap(),
        unedited_hash("q19d-unedited")
    );
    assert!(harness.tools_that_open().is_empty());
}

fn grouped_v1(photo: &Path) -> SidecarEdits {
    let edits = SidecarEdits::with_governor(governor());
    let mut stack = EditStack::default();
    stack
        .set_group([Op::Exposure(0.5), Op::Straighten(3.0)])
        .unwrap();
    edits.save(photo, &stack).unwrap();
    edits
}

#[test]
fn section_5_v1_group_undo_status_in_lightbox_and_library() {
    let dir = tempdir("s5-lightbox");
    let photo = photo(&dir);
    let mut harness = harness_for(&photo, grouped_v1(&photo));
    harness.open(0);
    harness.undo_edit();
    assert_eq!(harness.status(), "Undid 2 edits");

    let dir = tempdir("s5-library");
    let photo = photo_at(&dir);
    let edits = grouped_v1(&photo);
    let mut library = Harness::new(config_with_caption(
        &photo,
        Arc::new(edits),
        governor(),
        "Gradient",
    ));
    library.select(0);
    library.undo_edit();
    assert_eq!(library.library_status(), "Undid 2 edits on Gradient");
    let text = read_sidecar(&dir);
    assert!(
        section_lines(&text, "[fotella.undo:gradient.png]").is_empty(),
        "{text}"
    );
    let redo = section_lines(&text, "[fotella.redo:gradient.png]");
    assert!(
        redo.iter().any(|line| line == "0=@group:2"),
        "the group moved to redo: {text}"
    );
}

#[test]
fn section_5_single_kind_step_keeps_its_old_status() {
    let dir = tempdir("s5-single");
    let photo = photo(&dir);
    let edits = SidecarEdits::with_governor(governor());
    let mut stack = EditStack::default();
    stack.set(Op::Exposure(0.5)).unwrap();
    edits.save(&photo, &stack).unwrap();
    let mut harness = harness_for(&photo, edits);
    harness.open(0);
    harness.undo_edit();
    assert_eq!(
        harness.status(),
        format!("Undid {}", OpKind::Exposure.key())
    );

    let dir = tempdir("s5-single-lib");
    let photo = photo_at(&dir);
    let edits = SidecarEdits::with_governor(governor());
    edits.save(&photo, &stack).unwrap();
    let mut library = Harness::new(config_with_caption(
        &photo,
        Arc::new(edits),
        governor(),
        "Gradient",
    ));
    library.select(0);
    library.undo_edit();
    assert_eq!(library.library_status(), "Undid exposure on Gradient");
    let _ = dir;
}

#[test]
fn q8_reset_removes_the_op_and_undo_restores_it_on_v2_and_v3() {
    for version in [2, 3] {
        let dir = tempdir("q8");
        let photo = photo(&dir);
        let edits = SidecarEdits::with_governor(governor());
        let record = if version == 2 {
            StackRecord::V2(FloatStack::from_ops([Op::Exposure(0.5)]).unwrap())
        } else {
            StackRecord::V3(FinalCropStack::from_ops([Op::Exposure(0.5)]).unwrap())
        };
        edits.save_record(&photo, &record).unwrap();
        let mut harness = open_flushed(&photo, edits);
        let exposure = |h: &Harness| match h.saved_record().unwrap() {
            StackRecord::V2(s) => s.get(OpKind::Exposure),
            StackRecord::V3(s) => s.get(OpKind::Exposure),
            StackRecord::V1(s) => s.get(OpKind::Exposure),
        };
        harness.reset_edit(OpKind::Exposure);
        assert_eq!(exposure(&harness), None, "v{version} reset");
        harness.undo_edit();
        assert_eq!(
            exposure(&harness),
            Some(Op::Exposure(0.5)),
            "v{version} undo"
        );
    }
}

#[test]
fn q9_v3_drag_changes_the_stage_and_undo_follows_with_the_crop_tool_open() {
    let dir = tempdir("q9-drag");
    let photo = photo(&dir);
    let mut harness = open_flushed(&photo, save_v3(&photo, [Op::Straighten(1.0)]));
    let first = harness.stage_hash().unwrap();
    harness.drag_straighten(5.0);
    harness.flush_render().unwrap();
    assert_ne!(harness.stage_hash().unwrap(), first);

    let dir = tempdir("q9-undo");
    let photo = photo_at(&dir);
    let b = CropRect {
        x: 0.2,
        y: 0.2,
        w: 0.5,
        h: 0.5,
    };
    let edits = SidecarEdits::with_governor(governor());
    let mut record = FinalCropStack::from_ops([Op::Crop(rect_a())]).unwrap();
    record.set(Op::Crop(b)).unwrap();
    edits.save_record(&photo, &StackRecord::V3(record)).unwrap();
    let mut harness = open_flushed(&photo, edits);
    harness.open_crop_tool();
    assert_eq!(harness.crop_rect(), Some(b));
    harness.undo_edit();
    assert_eq!(harness.crop_rect(), Some(rect_a()));
}

#[test]
fn q10_history_is_offered_only_when_the_v3_journal_has_steps() {
    for (name, ops) in [
        ("q10-fresh", Vec::new()),
        ("q10-ops", vec![Op::Exposure(0.5)]),
    ] {
        let dir = tempdir(name);
        let photo = photo(&dir);
        let mut harness = harness_for(&photo, save_v3(&photo, ops));
        harness.open(0);
        assert!(!harness.history_offered().0, "{name}");
    }
    let dir = tempdir("q10-history");
    let photo = photo(&dir);
    let mut harness = harness_for(&photo, save_v3_with_history(&photo));
    harness.open(0);
    assert!(harness.history_offered().0);
}

/// WI-14a (step 25) changed two halves: Rotate on a version 3 record now
/// stores a Rotate op on that record, which stays version 3, and the neutral
/// picker opens. Before WI-14a, Rotate left the bytes alone.
#[test]
fn tools_v3_opens_five_v2_opens_none_and_rotate_turns_v3() {
    let dir = tempdir("tools-v3");
    let photo = photo(&dir);
    let mut harness = open_flushed(&photo, save_v3(&photo, [Op::Exposure(0.25)]));
    harness.rotate(RotateDir::Left);
    let after = read_sidecar(&dir);
    assert!(after.contains("render_version=3"), "{after}");
    assert!(after.contains("exposure=0.25"), "{after}");
    assert!(after.contains("rotate=rotate(3)"), "{after}");
    // WI-14a adds the neutral picker on version 3.
    assert_eq!(
        harness.tools_that_open(),
        vec!["crop", "straighten", "red-eye", "text", "neutral"]
    );

    let dir = tempdir("tools-v2");
    let photo = photo_at(&dir);
    let edits = SidecarEdits::with_governor(governor());
    let v2 = FloatStack::from_ops([Op::Exposure(0.25)]).unwrap();
    edits.save_record(&photo, &StackRecord::V2(v2)).unwrap();
    let mut harness = open_flushed(&photo, edits);
    assert!(harness.tools_that_open().is_empty());
}
