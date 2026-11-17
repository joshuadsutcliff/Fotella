//! The P4-I6 gate: Lucky, Reset All, paste adjustments, paste text, the text
//! handles, the crop presets and the straighten grid. Each edit lands as one
//! undo step, survives a restart, and undoes back to the prior bytes on disk.
//!
//! `fresh` below opens a NEW `SidecarEdits`, so it is a real restart.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use fotella_app::edits::SidecarEdits;
use fotella_app::thumbs::ThumbLoader;
use fotella_core::MemoryGovernor;
use fotella_edit::{
    render_linear_diagnostic, CropRect, EditStack, FinalCropStack, FloatStack, Levels,
    NeutralBalance, Op, OpKind, Rotate, StackRecord, TextBox, Tint,
};
use fotella_image::linear::LinearImage;
use fotella_ui::edit::{EditStore, MetadataChoice};
use fotella_ui::gallery::{self, preset_rect, CropPreset, Entry, Harness, ScaleMode};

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
    let dir = std::env::temp_dir().join(format!("fotella-p4-i6-{name}-{n}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

const WAVE_W: u32 = 200;
const WAVE_H: u32 = 150;

/// The non-flat fixture of P4-I2's pixel checks.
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

fn wave_named(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    image::RgbaImage::from_raw(WAVE_W, WAVE_H, wave_rgba())
        .unwrap()
        .save_with_format(&path, image::ImageFormat::Png)
        .unwrap();
    path
}

fn wave(dir: &Path) -> PathBuf {
    wave_named(dir, "gradient.png")
}

/// A mid-tone warm photo for Lucky: Picasa's Auto Color only sees pixels whose
/// channels sit within a factor of two of green (the saturated [`wave_rgba`]
/// fixture has none), and Auto Contrast needs a span short of full range.
fn cast_wave(dir: &Path) -> PathBuf {
    let tri = |at: u32, slope: u32| -> u32 {
        let phase = (at * slope) % 400;
        if phase < 200 {
            phase
        } else {
            400 - phase
        }
    };
    let path = dir.join("cast.png");
    image::RgbaImage::from_fn(WAVE_W, WAVE_H, |x, y| {
        image::Rgba([
            (70 + tri(x, 9) / 2) as u8,
            (60 + tri(y, 11) / 2) as u8,
            (50 + tri(x + y, 5) / 2) as u8,
            255,
        ])
    })
    .save_with_format(&path, image::ImageFormat::Png)
    .unwrap();
    path
}

fn config(photos: &[&Path], edits: Arc<dyn EditStore>) -> gallery::Config {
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
                path: p.to_path_buf(),
                caption: String::new(),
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
            governor: g,
            source: Arc::from(fotella_image::display::platform_source()),
            gpu: Err("the test opens no GPU device".to_string()),
        }),
    }
}

fn store() -> SidecarEdits {
    SidecarEdits::with_governor(governor())
}

fn save_v1(photo: &Path, ops: impl IntoIterator<Item = Op>) -> SidecarEdits {
    let edits = store();
    edits
        .save(photo, &EditStack::from_ops(ops).unwrap())
        .unwrap();
    edits
}

fn save_v2(photo: &Path, ops: impl IntoIterator<Item = Op>) -> SidecarEdits {
    let edits = store();
    let record = FloatStack::from_ops(ops).unwrap();
    edits.save_record(photo, &StackRecord::V2(record)).unwrap();
    edits
}

fn save_v3(photo: &Path, ops: impl IntoIterator<Item = Op>) -> SidecarEdits {
    let edits = store();
    let record = FinalCropStack::from_ops(ops).unwrap();
    edits.save_record(photo, &StackRecord::V3(record)).unwrap();
    edits
}

fn opened(photo: &Path, edits: impl EditStore + 'static) -> Harness {
    let mut harness = Harness::new(config(&[photo], Arc::new(edits)));
    harness.open(0);
    harness.flush_render().unwrap();
    harness
}

/// A new store and harness over the same files, as after a restart.
fn fresh(photo: &Path) -> Harness {
    opened(photo, store())
}

fn sidecar(photo: &Path) -> PathBuf {
    photo
        .parent()
        .unwrap()
        .join(fotella_app::sidecar::FOTELLA_SIDECAR)
}

fn bytes(photo: &Path) -> Option<String> {
    std::fs::read_to_string(sidecar(photo)).ok()
}

fn ops_of(harness: &Harness) -> Vec<Op> {
    match harness.saved_record().unwrap() {
        StackRecord::V1(s) => s.ops(),
        StackRecord::V2(s) => s.ops(),
        StackRecord::V3(s) => s.ops(),
    }
}

fn kinds_of(harness: &Harness) -> Vec<OpKind> {
    ops_of(harness).iter().map(Op::kind).collect()
}

/// The undo steps on disk for `photo`: a group header and its members are one.
fn steps(photo: &Path) -> usize {
    let name = photo.file_name().unwrap().to_str().unwrap();
    let header = format!("[fotella.undo:{name}]");
    let text = bytes(photo).unwrap_or_default();
    let lines: Vec<&str> = text
        .lines()
        .skip_while(|l| *l != header)
        .skip(1)
        .take_while(|l| !l.starts_with('['))
        // Numbered keys count lines; `journal_version` is not one.
        .filter(|l| {
            l.split_once('=')
                .is_some_and(|(k, _)| k.trim().bytes().all(|b| b.is_ascii_digit()))
        })
        .collect();
    let members: usize = lines
        .iter()
        .filter_map(|l| l.split_once("=@group:"))
        .map(|(_, n)| n.trim().parse::<usize>().unwrap())
        .sum();
    lines.len() - members
}

/// The sidecar without its redo section, which an undo adds by design.
fn without_redo(text: &str) -> String {
    let mut out = Vec::new();
    let mut in_redo = false;
    for line in text.lines() {
        if line.starts_with('[') {
            in_redo = line.starts_with("[fotella.redo:");
        }
        if !in_redo {
            out.push(line);
        }
    }
    out.join("\n").trim_end().to_owned()
}

/// Gate items a, b and c for one action on the fixture `edits` wrote.
fn one_step(
    photo: &Path,
    edits: SidecarEdits,
    act: impl FnOnce(&mut Harness),
    undid: Option<&str>,
) -> Harness {
    let mut harness = opened(photo, edits);
    let before = bytes(photo).expect("the fixture wrote a sidecar");
    let (ops_before, steps_before) = (ops_of(&harness), steps(photo));

    act(&mut harness);
    harness.flush_render().unwrap();
    let after = bytes(photo).unwrap();
    assert_ne!(before, after, "the action wrote the sidecar");
    assert_eq!(steps(photo), steps_before + 1, "exactly one undo step");
    let ops_after = ops_of(&harness);

    harness.undo_edit();
    if let Some(words) = undid {
        assert!(harness.status().contains(words), "{}", harness.status());
    }
    assert_eq!(
        without_redo(&bytes(photo).unwrap()),
        without_redo(&before),
        "one undo restores the bytes"
    );
    assert_eq!(ops_of(&harness), ops_before, "one undo restores the record");
    harness.redo_edit();
    assert_eq!(ops_of(&harness), ops_after);
    let redone = bytes(photo).unwrap();
    assert_eq!(without_redo(&redone), without_redo(&after));
    drop(harness);

    // A real restart: new store, nothing carried over, nothing written by opening.
    let mut restarted = fresh(photo);
    assert_eq!(bytes(photo).unwrap(), redone, "a reopen writes nothing");
    assert_eq!(
        ops_of(&restarted),
        ops_after,
        "the record survives a restart"
    );
    restarted.undo_edit();
    if let Some(words) = undid {
        assert!(restarted.status().contains(words), "{}", restarted.status());
    }
    assert_eq!(
        without_redo(&bytes(photo).unwrap()),
        without_redo(&before),
        "undo after a restart restores the prior state on disk"
    );
    assert_eq!(ops_of(&restarted), ops_before);
    restarted
}

fn text_box(words: &str, x: f32, y: f32) -> TextBox {
    TextBox::new(words, TextBox::DEFAULT_FAMILY)
        .unwrap()
        .with_position(x, y)
        .unwrap()
}

fn get_text(harness: &Harness) -> Option<TextBox> {
    ops_of(harness).into_iter().find_map(|o| match o {
        Op::Text(t) => Some(t),
        _ => None,
    })
}

/// The real store with an injected save failure.
struct Failing {
    inner: SidecarEdits,
    fail: Arc<AtomicBool>,
}

impl Failing {
    fn check(&self) -> Result<(), String> {
        if self.fail.load(Ordering::SeqCst) {
            Err("injected save failure".to_string())
        } else {
            Ok(())
        }
    }
}

impl EditStore for Failing {
    fn record_hash(&self, photo: &Path) -> Option<u64> {
        self.inner.record_hash(photo)
    }
    fn load(&self, photo: &Path) -> Result<EditStack, String> {
        self.inner.load(photo)
    }
    fn save(&self, photo: &Path, stack: &EditStack) -> Result<(), String> {
        self.check()?;
        self.inner.save(photo, stack)
    }
    fn export(
        &self,
        photo: &Path,
        stack: &EditStack,
        metadata: MetadataChoice,
    ) -> Result<PathBuf, String> {
        self.inner.export(photo, stack, metadata)
    }
    fn export_saved(&self, photo: &Path, metadata: MetadataChoice) -> Result<PathBuf, String> {
        self.inner.export_saved(photo, metadata)
    }
    fn load_record(&self, photo: &Path) -> Result<StackRecord, String> {
        self.inner.load_record(photo)
    }
    fn save_record(&self, photo: &Path, record: &StackRecord) -> Result<(), String> {
        self.check()?;
        self.inner.save_record(photo, record)
    }
    fn set_backend(&self, request: fotella_core::ComputeBackend) {
        self.inner.set_backend(request)
    }
    fn last_backend_record(&self) -> Option<fotella_core::backend::BackendRecord> {
        self.inner.last_backend_record()
    }
}

// ------------------------------------------------------------------- Lucky

#[test]
fn lucky_is_one_step_of_two_and_survives_a_restart() {
    let dir = tempdir("lucky");
    let photo = cast_wave(&dir);
    let edits = save_v1(&photo, [Op::Exposure(0.25)]);
    one_step(
        &photo,
        edits,
        |h| {
            assert_eq!(h.control_reason("I'm Feeling Lucky"), None);
            h.lucky();
        },
        Some("Undid 2 edits"),
    );
}

#[test]
fn lucky_stores_resolved_values_a_reload_does_not_rerun() {
    let dir = tempdir("lucky-stored");
    let photo = cast_wave(&dir);
    let mut harness = opened(&photo, save_v1(&photo, [Op::Exposure(0.25)]));
    harness.lucky();
    let stored = ops_of(&harness);
    assert!(stored.iter().any(|o| o.kind() == OpKind::Levels));
    assert!(stored.iter().any(|o| o.kind() == OpKind::NeutralBalance));
    let on_disk = bytes(&photo).unwrap();
    drop(harness);
    // The photo changes under the sidecar: rerun analysis would give other values.
    image::RgbaImage::from_fn(WAVE_W, WAVE_H, |x, _| {
        let v = (x % 40) as u8;
        image::Rgba([v, 20, 200, 255])
    })
    .save_with_format(&photo, image::ImageFormat::Png)
    .unwrap();
    let reloaded = fresh(&photo);
    assert_eq!(ops_of(&reloaded), stored);
    assert_eq!(bytes(&photo).unwrap(), on_disk);
}

/// WI-14a (step 25): Lucky stays off on version 2, which keeps its sliders
/// only, and is on for version 3, whose kept pixels it now reads.
#[test]
fn lucky_is_off_on_v2_and_on_for_v3() {
    let dir = tempdir("lucky-off");
    let photo = wave(&dir);
    let mut harness = opened(&photo, save_v2(&photo, [Op::Exposure(0.25)]));
    assert!(harness.control_reason("I'm Feeling Lucky").is_some());
    let before = bytes(&photo);
    harness.lucky();
    harness.flush_render().unwrap();
    assert_eq!(bytes(&photo), before, "version 2");

    let dir = tempdir("lucky-v3");
    let photo = wave(&dir);
    let mut harness = opened(&photo, save_v3(&photo, [Op::Exposure(0.25)]));
    assert_eq!(harness.control_reason("I'm Feeling Lucky"), None);
    let before = bytes(&photo).unwrap();
    harness.lucky();
    harness.flush_render().unwrap();
    let after = bytes(&photo).unwrap();
    assert_ne!(after, before, "Lucky stored nothing on version 3");
    assert!(after.contains("render_version=3"), "{after}");
    assert!(after.contains("exposure=0.25"), "{after}");
    assert!(
        after.contains("levels=") || after.contains("neutral"),
        "Lucky stored no Levels or neutral balance: {after}"
    );
}

#[test]
fn lucky_with_nothing_to_do_writes_nothing() {
    let dir = tempdir("lucky-none");
    let photo = dir.join("gradient.png");
    let grey = image::RgbaImage::from_fn(256, 64, |x, _| {
        let v = x as u8;
        image::Rgba([v, v, v, 255])
    });
    assert!(fotella_edit::auto_levels(grey.as_raw()).is_none());
    assert!(fotella_edit::auto_color(grey.as_raw()).is_none());
    grey.save_with_format(&photo, image::ImageFormat::Png)
        .unwrap();
    let mut harness = opened(&photo, store());
    let before = bytes(&photo);
    harness.lucky();
    assert_eq!(bytes(&photo), before);
    assert!(ops_of(&harness).is_empty());
    assert!(harness.status().contains("nothing changed"));
    assert_eq!(steps(&photo), 0);
}

// --------------------------------------------------------------- Reset All

#[test]
fn reset_all_is_one_step_and_survives_a_restart() {
    let dir = tempdir("reset");
    let photo = wave(&dir);
    let edits = save_v1(
        &photo,
        [
            Op::Rotate(Rotate::Cw90),
            Op::Contrast(1.3),
            Op::Exposure(0.5),
        ],
    );
    let restarted = one_step(&photo, edits, Harness::reset_all, Some("Undid 3 edits"));
    assert_eq!(kinds_of(&restarted).len(), 3);
}

#[test]
fn the_revert_menu_item_sends_reset_all() {
    let dir = tempdir("revert");
    let photo = wave(&dir);
    let mut harness = opened(&photo, save_v1(&photo, [Op::Exposure(0.5)]));
    assert_eq!(harness.menu_item("Revert"), Some((true, "")));
    harness.menu_press("Revert");
    assert!(ops_of(&harness).is_empty());
    assert_eq!(steps(&photo), 1, "a from_ops fixture holds no history");
    assert!(!harness.menu_item("Revert").unwrap().0);
}

#[test]
fn reset_all_on_an_empty_record_writes_nothing() {
    let dir = tempdir("reset-empty");
    let photo = wave(&dir);
    let mut harness = opened(&photo, store());
    assert!(bytes(&photo).is_none());
    harness.reset_all();
    assert!(bytes(&photo).is_none(), "no sidecar appears");
    drop(harness);

    let dir = tempdir("reset-empty-v3");
    let photo = wave(&dir);
    let mut harness = opened(&photo, save_v3(&photo, std::iter::empty::<Op>()));
    let before = bytes(&photo);
    harness.reset_all();
    assert_eq!(bytes(&photo), before, "byte-identical");
    assert_eq!(steps(&photo), 0);
}

#[test]
fn reset_all_on_v3_clears_rotate_crop_and_straighten_in_one_group() {
    let dir = tempdir("reset-v3");
    let photo = wave(&dir);
    let rect = CropRect {
        x: 0.1,
        y: 0.1,
        w: 0.7,
        h: 0.7,
    };
    let edits = save_v3(
        &photo,
        [
            Op::Rotate(Rotate::Cw90),
            Op::Crop(rect),
            Op::Straighten(2.5),
        ],
    );
    let mut harness = opened(&photo, edits);
    harness.reset_all();
    assert!(ops_of(&harness).is_empty(), "{:?}", harness.status());
    drop(harness);
    let mut restarted = fresh(&photo);
    assert!(ops_of(&restarted).is_empty());
    restarted.undo_edit();
    assert!(restarted.status().contains("Undid 3 edits"));
    assert_eq!(kinds_of(&restarted).len(), 3);
}

fn recipe_lines(text: &str) -> Vec<String> {
    text.lines()
        .filter(|l| l.starts_with(fotella_edit::sidecar::RAW_RECIPE_KEY_PREFIX))
        .map(str::to_owned)
        .collect()
}

#[test]
fn reset_all_on_v2_keeps_the_raw_recipe() {
    let dir = tempdir("reset-v2");
    let photo = wave(&dir);
    let mut record = FloatStack::from_ops([Op::Exposure(0.5), Op::Contrast(1.2)]).unwrap();
    let frame = fotella_image::RawFrame {
        width: 8,
        height: 8,
        bits_per_sample: 14,
        channels: 1,
        layout: fotella_image::SampleLayout::Cfa(fotella_image::CfaPattern {
            name: "RGGB".into(),
            width: 2,
            height: 2,
            colors: vec![0, 1, 1, 2],
        }),
        black_levels: vec![512.0; 4],
        white_levels: vec![16383; 4],
        wb_coeffs: [2.0, 1.0, 1.5, f32::NAN],
        color_matrices: vec![fotella_image::ColorMatrix {
            illuminant: 21,
            xyz_to_cam: vec![
                0.6722, -0.0635, -0.0963, -0.4287, 1.2460, 0.2028, -0.0908, 0.2162, 0.5668,
            ],
        }],
        orientation: 1,
        make: "Synthetic".into(),
        model: "Test 1".into(),
        pixels: fotella_image::RawPixels::U16(vec![4000; 64]),
    };
    let (_, recipe) = fotella_image::raw::develop_as_shot(&frame, "test").unwrap();
    record.set_raw_develop(Some(recipe));
    let edits = store();
    edits.save_record(&photo, &StackRecord::V2(record)).unwrap();
    let recipe_before = recipe_lines(&bytes(&photo).unwrap());
    assert!(!recipe_before.is_empty(), "the fixture carries a recipe");

    let mut harness = opened(&photo, edits);
    harness.reset_all();
    assert!(ops_of(&harness).is_empty(), "{}", harness.status());
    assert_eq!(recipe_lines(&bytes(&photo).unwrap()), recipe_before);
    drop(harness);
    let restarted = fresh(&photo);
    assert_eq!(recipe_lines(&bytes(&photo).unwrap()), recipe_before);
    match restarted.saved_record().unwrap() {
        StackRecord::V2(s) => assert!(s.raw_develop().is_some()),
        other => panic!("expected V2, got {other:?}"),
    }
}

/// The record the legacy app wrote, as `fotella-edit/tests/text.rs` holds it.
const LEGACY_TEXT: &str = "1;139;12;Hello Legacy;Andale Mono;0.151423,0.270512,0.055556,5.733205;v1,4284678174,4278190080,128.000000,1.000000,0.000000,0.468750,700,0,49152;;";

#[test]
fn reset_all_on_v1_keeps_a_legacy_caption_from_seeding_again() {
    let dir = tempdir("reset-seed");
    let photo = wave(&dir);
    std::fs::write(
        sidecar(&photo),
        format!("[gradient.png]\ntext={LEGACY_TEXT}\n"),
    )
    .unwrap();
    let mut harness = fresh(&photo);
    assert_eq!(
        get_text(&harness).map(|t| t.text().to_owned()),
        Some("Hello Legacy".to_owned()),
        "the legacy record seeds on the first open"
    );
    harness.reset_all();
    assert!(get_text(&harness).is_none(), "{}", harness.status());
    drop(harness);

    let mut restarted = fresh(&photo);
    assert!(
        get_text(&restarted).is_none(),
        "the caption does not return"
    );
    restarted.undo_edit();
    assert!(
        get_text(&restarted).is_some(),
        "and Reset All can be undone"
    );
}

#[test]
fn a_failed_save_holds_the_whole_group_for_retry_or_discard() {
    let dir = tempdir("reset-fail");
    let photo = wave(&dir);
    save_v1(&photo, [Op::Exposure(0.5), Op::Contrast(1.2)]);
    let before = bytes(&photo);
    let fail = Arc::new(AtomicBool::new(true));
    let mut harness = opened(
        &photo,
        Failing {
            inner: store(),
            fail: fail.clone(),
        },
    );
    let ops = ops_of(&harness);

    harness.reset_all();
    assert!(harness.status().contains("Could not save"));
    assert!(harness.is_dirty());
    assert_eq!(bytes(&photo), before, "no part of the group is on disk");
    harness.discard();
    assert_eq!(ops_of(&harness), ops);
    assert_eq!(bytes(&photo), before);

    harness.reset_all();
    assert!(harness.is_dirty());
    fail.store(false, Ordering::SeqCst);
    harness.retry();
    assert!(!harness.is_dirty());
    drop(harness);
    let mut restarted = fresh(&photo);
    assert!(
        ops_of(&restarted).is_empty(),
        "Retry landed the whole group"
    );
    restarted.undo_edit();
    assert!(restarted.status().contains("Undid 2 edits"));
    assert_eq!(ops_of(&restarted), ops);
}

// ----------------------------------------------------------- paste adjustments

fn two_photos(dir: &Path, first: Vec<Op>, second: Vec<Op>) -> (PathBuf, PathBuf) {
    let (a, b) = (wave_named(dir, "a.png"), wave_named(dir, "b.png"));
    save_v1(&a, first);
    save_v1(&b, second);
    (a, b)
}

fn go_to(harness: &mut Harness, index: usize) {
    harness.back_to_library();
    harness.open(index);
    harness.flush_render().unwrap();
}

fn rich_source() -> Vec<Op> {
    vec![
        Op::Rotate(Rotate::Cw90),
        Op::Crop(CropRect {
            x: 0.1,
            y: 0.1,
            w: 0.5,
            h: 0.5,
        }),
        Op::Straighten(1.5),
        Op::Text(text_box("Hi", 0.3, 0.3)),
        Op::Exposure(0.5),
        Op::Contrast(1.2),
    ]
}

#[test]
fn paste_adjustments_is_one_group_and_leaves_the_rest_alone() {
    let dir = tempdir("paste");
    let (a, b) = two_photos(&dir, rich_source(), vec![Op::Saturation(0.3)]);
    let mut harness = Harness::new(config(&[&a, &b], Arc::new(store())));
    harness.open(0);
    harness.flush_render().unwrap();
    assert!(!harness.menu_item("Paste All Effects").unwrap().0);
    harness.menu_press("Copy All Effects");
    go_to(&mut harness, 1);
    let before = bytes(&b).unwrap();
    let before_steps = steps(&b);
    harness.menu_press("Paste All Effects");
    harness.flush_render().unwrap();
    assert_eq!(steps(&b), before_steps + 1);
    let mut kinds = kinds_of(&harness);
    kinds.sort_by_key(|k| k.key());
    let mut want = vec![OpKind::Saturation, OpKind::Exposure, OpKind::Contrast];
    want.sort_by_key(|k| k.key());
    assert_eq!(kinds, want, "none of the six excluded kinds came over");

    // Pasting the same thing again is no step and no write.
    let after = bytes(&b).unwrap();
    harness.paste_adjustments();
    assert_eq!(bytes(&b).unwrap(), after);
    assert_eq!(steps(&b), before_steps + 1);
    assert!(harness.status().contains("nothing changed"));

    harness.undo_edit();
    assert!(harness.status().contains("Undid 2 edits"));
    assert_eq!(without_redo(&bytes(&b).unwrap()), without_redo(&before));
}

#[test]
fn paste_adjustments_passes_the_step_gate() {
    let dir = tempdir("paste-gate-2");
    let (a, b) = two_photos(
        &dir,
        vec![Op::Exposure(0.5), Op::Contrast(1.2)],
        vec![Op::Saturation(0.3)],
    );
    let before = bytes(&b).unwrap();
    let mut harness = Harness::new(config(&[&a, &b], Arc::new(store())));
    harness.open(0);
    harness.flush_render().unwrap();
    harness.copy_adjustments();
    go_to(&mut harness, 1);
    harness.paste_adjustments();
    harness.flush_render().unwrap();
    let after_ops = ops_of(&harness);
    drop(harness);

    let mut restarted = Harness::new(config(&[&a, &b], Arc::new(store())));
    restarted.open(1);
    restarted.flush_render().unwrap();
    assert_eq!(ops_of(&restarted), after_ops);
    restarted.undo_edit();
    assert!(restarted.status().contains("Undid 2 edits"));
    assert_eq!(without_redo(&bytes(&b).unwrap()), without_redo(&before));
}

/// V1 source holding slider kinds, kinds with no slider and an effect shape kind.
fn mixed_source() -> Vec<Op> {
    vec![
        Op::FillLight(0.3),
        Op::Highlights(0.3),
        Op::Sepia(0.4),
        Op::Levels(Levels::new(0.1, 0.9).unwrap()),
        Op::NeutralBalance(NeutralBalance {
            l: 1.1,
            m: 1.0,
            s: 0.9,
        }),
        Op::Tint(Tint::new([200, 100, 50], 0.5).unwrap()),
    ]
}

/// The narrowed paste on a V2 or V3 target, through a restart and an undo.
fn narrowed_paste(v3: bool, landed: &[OpKind], skipped: usize) {
    let dir = tempdir("paste-narrow");
    let (a, b) = (wave_named(&dir, "a.png"), wave_named(&dir, "b.png"));
    save_v1(&a, mixed_source());
    let target = [Op::Contrast(1.2)];
    if v3 {
        save_v3(&b, target);
    } else {
        save_v2(&b, target);
    }
    let before = bytes(&b).unwrap();
    let mut harness = Harness::new(config(&[&a, &b], Arc::new(store())));
    harness.open(0);
    harness.flush_render().unwrap();
    harness.copy_adjustments();
    go_to(&mut harness, 1);
    let start = steps(&b);
    assert!(harness.menu_item("Paste All Effects").unwrap().0);
    harness.paste_adjustments();
    harness.flush_render().unwrap();
    assert_eq!(steps(&b), start + 1, "one undo step");
    assert_eq!(
        harness.status(),
        format!(
            "Pasted {} adjustments; {skipped} are off for this record",
            landed.len()
        )
    );
    let mut want = landed.to_vec();
    want.push(OpKind::Contrast);
    want.sort_by_key(|k| k.key());
    let mut got = kinds_of(&harness);
    got.sort_by_key(|k| k.key());
    assert_eq!(got, want, "only the slider kinds land");
    let ops = ops_of(&harness);
    drop(harness);

    let mut restarted = Harness::new(config(&[&a, &b], Arc::new(store())));
    restarted.open(1);
    restarted.flush_render().unwrap();
    assert_eq!(ops_of(&restarted), ops);
    restarted.undo_edit();
    assert!(
        restarted
            .status()
            .contains(&format!("Undid {} edits", landed.len())),
        "{}",
        restarted.status()
    );
    assert_eq!(without_redo(&bytes(&b).unwrap()), without_redo(&before));
    assert_eq!(kinds_of(&restarted), vec![OpKind::Contrast]);
}

#[test]
fn paste_on_v2_lands_only_fill_light_and_tuning_kinds() {
    narrowed_paste(false, &[OpKind::FillLight, OpKind::Highlights], 4);
}

#[test]
fn paste_on_v3_also_lands_the_plain_effect_amounts() {
    // WI-14a (step 25): Tint's colour has a live control on version 3 now,
    // so Tint pastes too.
    narrowed_paste(
        true,
        &[
            OpKind::FillLight,
            OpKind::Highlights,
            OpKind::Sepia,
            OpKind::Tint,
        ],
        2,
    );
}

#[test]
fn paste_with_every_kind_off_writes_nothing_and_is_not_offered() {
    for v3 in [false, true] {
        let dir = tempdir("paste-skipped");
        let (a, b) = (wave_named(&dir, "a.png"), wave_named(&dir, "b.png"));
        save_v1(
            &a,
            [
                Op::Levels(Levels::new(0.1, 0.9).unwrap()),
                // WI-14a: Tint pastes on version 3 now. Film Grain's seed has
                // no control on version 2 or 3, so it stays off on both.
                Op::FilmGrain(fotella_edit::FilmGrain::new(0.5, 7).unwrap()),
            ],
        );
        if v3 {
            save_v3(&b, [Op::Contrast(1.2)]);
        } else {
            save_v2(&b, [Op::Contrast(1.2)]);
        }
        let before = bytes(&b);
        let mut harness = Harness::new(config(&[&a, &b], Arc::new(store())));
        harness.open(0);
        harness.flush_render().unwrap();
        harness.copy_adjustments();
        go_to(&mut harness, 1);
        assert_eq!(
            harness.menu_item("Paste All Effects"),
            Some((false, "The copied adjustments are off for this record"))
        );
        let start = steps(&b);
        harness.paste_adjustments();
        assert_eq!(bytes(&b), before, "byte-identical");
        assert_eq!(steps(&b), start);
        assert!(
            harness.status().contains("2 adjustments are off"),
            "{}",
            harness.status()
        );
    }
}

// ----------------------------------------------------------------- paste text

#[test]
fn paste_text_is_one_plain_step_across_two_photos_on_v1_and_v3() {
    for v3 in [false, true] {
        let dir = tempdir("paste-text");
        let (a, b) = (wave_named(&dir, "a.png"), wave_named(&dir, "b.png"));
        let target = [Op::Exposure(0.5)];
        let source = text_box("Caption", 0.3, 0.6);
        if v3 {
            save_v3(&a, [Op::Text(source.clone())]);
            save_v3(&b, target);
        } else {
            save_v1(&a, [Op::Text(source.clone())]);
            save_v1(&b, target);
        }
        let mut harness = Harness::new(config(&[&a, &b], Arc::new(store())));
        harness.open(0);
        harness.flush_render().unwrap();
        assert!(harness.menu_item("Paste Text").is_some_and(|(on, _)| !on));
        harness.menu_press("Copy Text");
        go_to(&mut harness, 1);
        let before = bytes(&b).unwrap();
        let start = steps(&b);
        assert!(harness.menu_item("Paste Text").unwrap().0);
        harness.menu_press("Paste Text");
        harness.flush_render().unwrap();
        assert_eq!(get_text(&harness), Some(source.clone()));
        assert_eq!(steps(&b), start + 1);
        let after = bytes(&b).unwrap();

        harness.paste_text();
        assert_eq!(bytes(&b).unwrap(), after, "the same text again is no step");
        drop(harness);

        let mut restarted = Harness::new(config(&[&a, &b], Arc::new(store())));
        restarted.open(1);
        restarted.flush_render().unwrap();
        assert_eq!(get_text(&restarted), Some(source));
        restarted.undo_edit();
        assert_eq!(without_redo(&bytes(&b).unwrap()), without_redo(&before));
        assert!(get_text(&restarted).is_none());
    }
}

#[test]
fn paste_text_is_off_on_v2() {
    let dir = tempdir("paste-text-v2");
    let (a, b) = (wave_named(&dir, "a.png"), wave_named(&dir, "b.png"));
    save_v1(&a, [Op::Text(text_box("Caption", 0.3, 0.6))]);
    save_v2(&b, [Op::Exposure(0.5)]);
    let mut harness = Harness::new(config(&[&a, &b], Arc::new(store())));
    harness.open(0);
    harness.flush_render().unwrap();
    harness.copy_text();
    go_to(&mut harness, 1);
    let before = bytes(&b);
    assert_eq!(
        harness.menu_item("Paste Text"),
        Some((false, "Editing is off for this photo"))
    );
    harness.paste_text();
    assert_eq!(bytes(&b), before);
    assert!(get_text(&harness).is_none());
}

// --------------------------------------------------------------- text handles

fn drag_handle(harness: &mut Harness, from: (f32, f32), to: (f32, f32)) {
    harness.hover(from.0, from.1);
    harness.text_press();
    harness.hover((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0);
    harness.hover(to.0, to.1);
    harness.text_release();
}

#[test]
fn a_move_handle_drag_is_one_step_on_v3_and_v1() {
    for v3 in [true, false] {
        let dir = tempdir("handle-step");
        let photo = wave(&dir);
        let ops = [Op::Text(text_box("Hi", 0.25, 0.75))];
        let edits = if v3 {
            save_v3(&photo, ops)
        } else {
            save_v1(&photo, ops)
        };
        let restarted = one_step(
            &photo,
            edits,
            |h| {
                h.open_stage_tool("text");
                let (centre, _) = h.text_handles().expect("handles on stored text");
                drag_handle(h, centre, (0.6, 0.4));
                assert_eq!(get_text(h).unwrap().position(), [0.6, 0.4]);
            },
            None,
        );
        assert_eq!(get_text(&restarted).unwrap().position(), [0.25, 0.75]);
    }
}

#[test]
fn a_size_handle_drag_is_one_step_and_changes_only_the_size() {
    let dir = tempdir("handle-size");
    let photo = wave(&dir);
    let start = text_box("Hi", 0.25, 0.75);
    let edits = save_v3(&photo, [Op::Text(start.clone())]);
    one_step(
        &photo,
        edits,
        |h| {
            h.open_stage_tool("text");
            let (_, sizer) = h.text_handles().unwrap();
            drag_handle(h, sizer, (0.65, 0.75));
            let got = get_text(h).unwrap();
            assert!(got.size() > start.size(), "{}", got.size());
            assert_eq!(got.position(), start.position());
        },
        None,
    );
}

#[test]
fn leaving_the_stage_commits_the_drag_once_and_a_press_alone_writes_nothing() {
    let dir = tempdir("handle-exit");
    let photo = wave(&dir);
    let mut harness = opened(
        &photo,
        save_v3(&photo, [Op::Text(text_box("Hi", 0.25, 0.75))]),
    );
    harness.open_stage_tool("text");
    let (centre, _) = harness.text_handles().unwrap();
    let before = bytes(&photo);
    harness.hover(centre.0, centre.1);
    harness.text_press();
    harness.text_release();
    assert_eq!(bytes(&photo), before, "a press and release moved nothing");
    let start = steps(&photo);
    harness.hover(centre.0, centre.1);
    harness.text_press();
    harness.hover(0.5, 0.5);
    harness.text_release();
    harness.text_release();
    assert_eq!(steps(&photo), start + 1);
}

#[test]
fn a_press_away_from_a_handle_still_places_the_text() {
    let dir = tempdir("handle-away");
    let photo = wave(&dir);
    let mut harness = opened(
        &photo,
        save_v3(&photo, [Op::Text(text_box("Hi", 0.25, 0.75))]),
    );
    harness.open_stage_tool("text");
    harness.hover(0.9, 0.1);
    let start = steps(&photo);
    harness.text_press();
    harness.text_release();
    assert_eq!(get_text(&harness).unwrap().position(), [0.9, 0.1]);
    assert_eq!(steps(&photo), start + 1);
}

#[test]
fn no_text_means_no_handles_and_v2_keeps_the_tool_off() {
    let dir = tempdir("handle-none");
    let photo = wave(&dir);
    let mut harness = opened(&photo, save_v3(&photo, [Op::Exposure(0.5)]));
    harness.open_stage_tool("text");
    assert!(harness.text_handles().is_none());
    drop(harness);

    let dir = tempdir("handle-v2");
    let photo = wave(&dir);
    let mut harness = opened(
        &photo,
        save_v2(&photo, [Op::Text(text_box("Hi", 0.25, 0.75))]),
    );
    harness.open_stage_tool("text");
    assert!(harness.text_handles().is_none());
    let before = bytes(&photo);
    harness.hover(0.25, 0.75);
    harness.text_press();
    harness.hover(0.5, 0.5);
    harness.text_release();
    assert_eq!(bytes(&photo), before);
}

fn rgb_distance(actual: &[u8], expected: &[u8]) -> (u8, f64) {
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

fn reference(record: &StackRecord, width: u32, height: u32, rgba: &[u8], id: u64) -> Vec<u8> {
    let source = LinearImage::from_srgb8(width, height, rgba).unwrap();
    render_linear_diagnostic(record, source, id)
        .unwrap()
        .to_srgb8()
}

/// Q16 at P4-I6: a drag on V3 stores fractions the tier 2 reference draws in the
/// same place, on a frame with a crop and a straighten.
#[test]
fn q16_a_dragged_text_matches_the_tier_2_reference() {
    let dir = tempdir("handle-pixels");
    let photo = wave(&dir);
    let base = [
        Op::Crop(CropRect {
            x: 0.12,
            y: 0.10,
            w: 0.72,
            h: 0.76,
        }),
        Op::Straighten(2.5),
    ];
    let start = text_box("Hi", 0.25, 0.75);
    let mut ops = base.to_vec();
    ops.push(Op::Text(start.clone()));
    let mut harness = opened(&photo, save_v3(&photo, ops));
    harness.open_stage_tool("text");
    let (centre, _) = harness.text_handles().unwrap();
    drag_handle(&mut harness, centre, (0.6, 0.4));
    harness.flush_render().unwrap();

    let (w, h, actual) = harness.stage_pixels().expect("a rendered stage");
    let (pw, ph, proxy) = harness.stage_proxy().expect("a proxy");
    assert_eq!(
        (pw, ph),
        (WAVE_W, WAVE_H),
        "the proxy is 1:1 with the source"
    );
    let id = harness.source_id().unwrap();
    let record = harness.saved_record().unwrap();
    let expected = reference(&record, pw, ph, &proxy, id);
    assert_eq!(actual.len(), expected.len());
    assert_eq!(actual.len(), (w * h * 4) as usize);
    non_flat::assert_non_flat(&expected, w, h, 0.02);
    non_flat::assert_shift_fails(&expected, w, h, passes);
    let (linf, mae) = rgb_distance(&actual, &expected);
    eprintln!("handle pixels: stage {w}x{h} linf {linf} mae {mae:.6}");
    assert!(passes(&actual, &expected), "linf {linf} mae {mae}");

    // Paired positive control: the text where it was before the drag.
    let mut undragged = base.to_vec();
    undragged.push(Op::Text(start));
    let control = StackRecord::V3(FinalCropStack::from_ops(undragged).unwrap());
    let control = reference(&control, pw, ph, &proxy, id);
    assert!(
        !passes(&actual, &control),
        "the state before the drag must fail the oracle"
    );
}

// --------------------------------------------------------------- crop presets

fn assert_aspect(harness: &Harness, long: f32, short: f32, landscape: bool) {
    let (w, h, _) = harness.stage_pixels().expect("a rendered stage");
    let (w, h) = (w as f32, h as f32);
    let (a, b) = if landscape {
        (long, short)
    } else {
        (short, long)
    };
    assert!(
        (w * b / a - h).abs() <= 1.0 || (h * a / b - w).abs() <= 1.0,
        "{w} by {h} is not {a}:{b}"
    );
}

#[test]
fn a_crop_preset_then_apply_is_one_step_and_survives_a_restart() {
    let dir = tempdir("preset");
    let photo = wave(&dir);
    let edits = save_v1(&photo, [Op::Exposure(0.25)]);
    one_step(
        &photo,
        edits,
        |h| {
            h.open_crop_tool();
            h.flush_render().unwrap();
            h.crop_preset(CropPreset::Square);
            h.crop_apply();
        },
        None,
    );
}

#[test]
fn crop_presets_keep_their_pixel_aspect_unrotated_and_rotated() {
    for (rotated, landscape) in [(false, true), (true, false)] {
        for (preset, long, short) in [
            (CropPreset::Square, 1.0, 1.0),
            (CropPreset::ThreeTwo, 3.0, 2.0),
            (CropPreset::FourThree, 4.0, 3.0),
            (CropPreset::SixteenNine, 16.0, 9.0),
        ] {
            let dir = tempdir("preset-aspect");
            let photo = wave(&dir);
            let ops = if rotated {
                vec![Op::Rotate(Rotate::Cw90)]
            } else {
                vec![Op::Exposure(0.25)]
            };
            let mut harness = opened(&photo, save_v1(&photo, ops));
            harness.open_crop_tool();
            harness.flush_render().unwrap();
            harness.crop_preset(preset);
            harness.crop_apply();
            harness.flush_render().unwrap();
            assert_aspect(&harness, long, short, landscape);
        }
    }
}

#[test]
fn crop_presets_stay_uncommitted_until_apply_and_cancel_leaves_no_step() {
    let dir = tempdir("preset-cancel");
    let photo = wave(&dir);
    let mut harness = opened(&photo, save_v1(&photo, [Op::Exposure(0.25)]));
    let before = bytes(&photo);
    let ops = ops_of(&harness);
    harness.open_crop_tool();
    harness.flush_render().unwrap();
    let start = harness.crop_rect().unwrap();
    harness.crop_preset(CropPreset::Free);
    assert_eq!(
        harness.crop_rect(),
        Some(start),
        "Free leaves the rectangle"
    );
    harness.crop_preset(CropPreset::SixteenNine);
    assert_ne!(harness.crop_rect(), Some(start));
    assert_eq!(bytes(&photo), before, "zero steps until Apply");
    harness.close_stage_tool("crop");
    assert_eq!(bytes(&photo), before);
    assert_eq!(ops_of(&harness), ops);
}

#[test]
fn a_preset_is_refused_until_the_open_crop_render_lands() {
    let dir = tempdir("preset-stale");
    let photo = wave(&dir);
    let rect = CropRect {
        x: 0.0,
        y: 0.0,
        w: 0.5,
        h: 1.0,
    };
    let mut harness = opened(&photo, save_v1(&photo, [Op::Crop(rect)]));
    harness.open_crop_tool();
    harness.crop_preset(CropPreset::Square);
    assert_eq!(
        harness.crop_rect(),
        Some(rect),
        "the stale frame is not used"
    );
    assert!(harness.status().contains("rendering"));
    harness.flush_render().unwrap();
    harness.crop_preset(CropPreset::Square);
    let r = harness.crop_rect().unwrap();
    assert!(((r.w * WAVE_W as f32) - (r.h * WAVE_H as f32)).abs() <= 1.0);
}

#[test]
fn preset_rect_orients_to_the_frames_long_side() {
    let wide = preset_rect(CropPreset::ThreeTwo, (150.0, 200.0)).unwrap();
    assert!(
        wide.w * 150.0 < wide.h * 200.0,
        "portrait frame, portrait crop"
    );
    assert_eq!(preset_rect(CropPreset::Free, (150.0, 200.0)), None);
    assert_eq!(
        preset_rect(CropPreset::Original, (150.0, 200.0)),
        Some(CropRect::FULL)
    );
}

// ------------------------------------------------------------- straighten grid

#[test]
fn the_straighten_grid_writes_nothing_and_panning_still_moves_the_view() {
    let dir = tempdir("grid");
    let photo = wave(&dir);
    let mut harness = opened(&photo, save_v1(&photo, [Op::Exposure(0.25)]));
    assert!(harness.straighten_grid().is_none());
    let before = bytes(&photo);
    harness.open_stage_tool("straighten");
    let lines = harness.straighten_grid().expect("the grid shows");
    assert!(!lines.is_empty());
    assert!(lines.windows(2).all(|w| w[0] < w[1]));
    assert!(lines.iter().all(|f| *f > 0.0 && *f < 1.0));
    assert_eq!(bytes(&photo), before, "opening it writes nothing");

    harness.set_mode(ScaleMode::Fill);
    harness.set_relative(3.0);
    let centre = harness.viewport().unwrap().centre;
    harness.pan(40.0, 30.0);
    assert_ne!(harness.viewport().unwrap().centre, centre, "panning moves");
    assert_eq!(bytes(&photo), before, "panning writes nothing");
    harness.close_stage_tool("straighten");
    assert!(harness.straighten_grid().is_none());
}

// ---------------------------------------------------------------- Auto Tuning

#[test]
fn auto_tuning_stays_off_with_its_reason() {
    for v3 in [false, true] {
        let dir = tempdir("tuning");
        let photo = wave(&dir);
        let edits = if v3 {
            save_v3(&photo, [Op::Exposure(0.25)])
        } else {
            save_v1(&photo, [Op::Exposure(0.25)])
        };
        let harness = opened(&photo, edits);
        assert_eq!(
            harness.control_reason("Auto Tuning"),
            Some("No automatic tuning analysis yet")
        );
    }
}
