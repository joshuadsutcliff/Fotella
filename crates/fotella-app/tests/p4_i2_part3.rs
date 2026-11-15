//! Falsifiers of the last P4-I2 part: reverse staleness (departures ruling
//! item 9), Option B (contract section 7) and Q17's promotion half.
//!
//! These tests are written before the fix. Several are expected to fail on the
//! unfixed tree; none of them may be weakened to make them pass.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use fotella_app::edits::SidecarEdits;
use fotella_app::raw::RawSources;
use fotella_app::thumbs::ThumbLoader;
use fotella_core::MemoryGovernor;
use fotella_edit::{EditStack, FinalCropStack, FloatStack, Op, StackRecord};
use fotella_ui::edit::{EditStore, MetadataChoice, RotateDir};
use fotella_ui::gallery::{self, Entry, Harness};

const MALFORMED: &str = "0=@future:a:b";
const UNDO_HEADER: &str = "[fotella.undo:gradient.png]";
const RAW_UNDO_HEADER: &str = "[fotella.undo:shot.cr2]";
const RAW_REDO_HEADER: &str = "[fotella.redo:shot.cr2]";

fn governor() -> MemoryGovernor {
    fotella_core::PerformanceSettings::default()
        .memory_governor()
        .expect("default performance settings provide a governor")
}

fn tempdir(name: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("fotella-p4-i2c-{name}-{n}-{}", std::process::id()));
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
    let text = read_sidecar(dir);
    let out = if text.contains(UNDO_HEADER) {
        text.replacen(UNDO_HEADER, &format!("{UNDO_HEADER}\n{line}"), 1)
    } else {
        format!("{}\n{UNDO_HEADER}\n{line}\n", text.trim_end())
    };
    std::fs::write(sidecar_path(dir), out).unwrap();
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

// ------------------------------------------------- A. reverse staleness

#[derive(Clone, Copy)]
enum Overwrite {
    V3,
    V2,
    V3Flagged,
    FlaggedV1AfterFocus,
}

const VERBS: [&str; 3] = ["undo", "redo", "rotate"];

fn two_ops() -> Vec<Op> {
    vec![Op::Exposure(0.5), Op::Straighten(2.5)]
}

/// Run one verb on a fresh fixture: a V1 photo with a journal is focused, the
/// record is then overwritten behind the UI, and the verb fires. Returns the
/// failures found, empty when the verb behaved.
fn run_staleness(
    verb: &str,
    overwrite: Overwrite,
    want: &str,
    forbid: Option<&str>,
) -> Vec<String> {
    let dir = tempdir(&format!("stale-{verb}"));
    let photo = photo(&dir);
    let mut stack = EditStack::default();
    for op in two_ops() {
        stack.set(op).unwrap();
    }
    let edits = SidecarEdits::with_governor(governor());
    edits.save(&photo, &stack).unwrap();
    let mut library = library_for(&photo, edits);
    if verb == "redo" {
        library.undo_edit();
    }

    // The overwrite goes through a second store, bypassing the UI.
    let other = SidecarEdits::with_governor(governor());
    match overwrite {
        Overwrite::V3 | Overwrite::V3Flagged => {
            let record = FinalCropStack::from_ops(two_ops()).unwrap();
            other.save_record(&photo, &StackRecord::V3(record)).unwrap();
        }
        Overwrite::V2 => {
            let record = FloatStack::from_ops(two_ops()).unwrap();
            other.save_record(&photo, &StackRecord::V2(record)).unwrap();
        }
        Overwrite::FlaggedV1AfterFocus => {}
    }
    if matches!(
        overwrite,
        Overwrite::V3Flagged | Overwrite::FlaggedV1AfterFocus
    ) {
        inject_undo_line(&dir, MALFORMED);
    }

    let before = read_sidecar(&dir);
    match verb {
        "undo" => library.undo_edit(),
        "redo" => library.redo_edit(),
        _ => library.rotate(RotateDir::Right),
    }
    let status = library.library_status();
    let after = read_sidecar(&dir);

    let mut failures = Vec::new();
    if !status.contains(want) {
        failures.push(format!("{verb}: status lacks {want:?}: {status:?}"));
    }
    if let Some(forbid) = forbid {
        if status.contains(forbid) {
            failures.push(format!("{verb}: status contains {forbid:?}: {status:?}"));
        }
    }
    if before != after {
        failures.push(format!(
            "{verb}: sidecar bytes changed (status {status:?})\n--- before ---\n{before}\n--- after ---\n{after}\n--- end ---"
        ));
    }
    failures
}

fn staleness(overwrite: Overwrite, want: &str, forbid: Option<&str>) {
    let failures: Vec<String> = VERBS
        .iter()
        .flat_map(|verb| run_staleness(verb, overwrite, want, forbid))
        .collect();
    assert!(
        failures.is_empty(),
        "{} staleness failure(s):\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn staleness_v3() {
    staleness(Overwrite::V3, "render version 3", None);
}

#[test]
fn staleness_v2() {
    staleness(Overwrite::V2, "render version 2", None);
}

#[test]
fn staleness_flagged_v3() {
    staleness(Overwrite::V3Flagged, "journal", Some("render version"));
}

#[test]
fn staleness_flagged_v1_after_focus() {
    staleness(Overwrite::FlaggedV1AfterFocus, "journal", None);
}

// ------------------------------------------------------------ B. Option B

const FIXTURE_NAME: &str = "eos20d-raw.cr2";

fn raw_fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/raw/eos20d-raw.cr2")
}

fn raw_store() -> SidecarEdits {
    let worker = fotella_app::raw::worker_path();
    assert!(
        worker.is_file(),
        "no fotella-raw-worker at {}",
        worker.display()
    );
    let governor = governor();
    let raw = Arc::new(RawSources::new(worker, governor.clone()));
    SidecarEdits::with_governor(governor).with_raw(raw)
}

#[test]
fn option_b_load_record_on_a_raw_with_no_sidecar_is_an_empty_v3_with_no_decode() {
    let dir = tempdir("optb-empty");
    let p = dir.join("shot.cr2");
    assert!(!p.exists());
    let store = SidecarEdits::with_governor(governor());
    assert_eq!(
        store.load_record(&p).unwrap(),
        StackRecord::V3(FinalCropStack::empty_parity())
    );
}

#[test]
fn option_b_non_empty_v1_raw_is_returned_as_stored() {
    let dir = tempdir("optb-v1raw");
    let p = dir.join("shot.cr2");
    std::fs::write(&p, b"not a real raw").unwrap();
    let store = SidecarEdits::with_governor(governor());
    let mut stack = EditStack::default();
    stack.set(Op::Exposure(0.5)).unwrap();
    store.save(&p, &stack).unwrap();
    let back = store.load_record(&p).unwrap();
    assert!(
        matches!(&back, StackRecord::V1(s) if !s.is_empty()),
        "{back:?}"
    );
}

#[test]
fn option_b_an_empty_non_raw_stays_v1() {
    let dir = tempdir("optb-png");
    let p = photo(&dir);
    let store = SidecarEdits::with_governor(governor());
    let back = store.load_record(&p).unwrap();
    assert!(
        matches!(&back, StackRecord::V1(s) if s.is_empty()),
        "{back:?}"
    );
}

#[test]
fn option_b_a_v2_raw_stays_v2() {
    let dir = tempdir("optb-v2raw");
    let p = dir.join("shot.cr2");
    std::fs::write(&p, b"not a real raw").unwrap();
    let store = SidecarEdits::with_governor(governor());
    let mut stack = FloatStack::new();
    stack.set(Op::Exposure(0.3)).unwrap();
    let record = StackRecord::V2(stack);
    store.save_record(&p, &record).unwrap();
    let fresh = SidecarEdits::with_governor(governor());
    assert_eq!(fresh.load_record(&p).unwrap(), record);
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

#[test]
fn option_b_unedited_raw_export_compares_identical() {
    let dir_a = tempdir("optb-export-a");
    let dir_b = tempdir("optb-export-b");
    let pa = dir_a.join(FIXTURE_NAME);
    let pb = dir_b.join(FIXTURE_NAME);
    std::fs::copy(raw_fixture(), &pa).unwrap();
    std::fs::copy(raw_fixture(), &pb).unwrap();

    // A: no sidecar at all.
    let store_a = raw_store();
    assert!(!sidecar_path(&dir_a).exists());

    // B: an empty V2 record saved through the governed route, as the control.
    let store_b = raw_store();
    store_b
        .save_record(&pb, &StackRecord::V2(FloatStack::new()))
        .unwrap();
    let fresh_b = raw_store();
    let loaded_b = fresh_b.load_record(&pb).unwrap();
    assert!(
        matches!(loaded_b, StackRecord::V2(_)),
        "an empty V2 saved this way must read back V2: {loaded_b:?}"
    );

    let out_a = store_a.export_saved(&pa, MetadataChoice::Strip).unwrap();
    let out_b = fresh_b.export_saved(&pb, MetadataChoice::Strip).unwrap();
    let bytes_a = std::fs::read(&out_a).unwrap();
    let bytes_b = std::fs::read(&out_b).unwrap();
    assert!(!bytes_a.is_empty());
    println!(
        "P4I2_UNEDITED_RAW_EXPORT len={} fnv1a64={:016x}",
        bytes_a.len(),
        fnv1a64(&bytes_a)
    );
    println!(
        "P4I2_UNEDITED_RAW_EXPORT_CONTROL len={} fnv1a64={:016x}",
        bytes_b.len(),
        fnv1a64(&bytes_b)
    );
    assert_eq!(bytes_a.len(), bytes_b.len(), "export lengths differ");
    assert!(bytes_a == bytes_b, "export bytes differ");
}

#[test]
fn option_b_library_rotate_on_an_unedited_raw_refuses() {
    let dir = tempdir("optb-rotate");
    let p = dir.join("shot.cr2");
    std::fs::copy(raw_fixture(), &p).unwrap();
    let mut library = library_for(&p, SidecarEdits::with_governor(governor()));
    library.rotate(RotateDir::Right);
    let status = library.library_status();
    assert!(status.contains("render version 5"), "{status:?}");
    assert!(
        !sidecar_path(&dir).exists(),
        "rotate wrote a sidecar: {}",
        std::fs::read_to_string(sidecar_path(&dir)).unwrap_or_default()
    );
    let store = SidecarEdits::with_governor(governor());
    assert_eq!(
        store.load_record(&p).unwrap(),
        StackRecord::V3(FinalCropStack::empty_parity())
    );
}

// ------------------------------------------------- C. Q17 promotion half

/// A RAW-named photo with a hand-written sidecar: an empty edit section and,
/// when `undo_line` is given, an undo section carrying that line.
fn raw_with_sidecar(name: &str, undo_line: Option<&str>) -> (PathBuf, PathBuf) {
    let dir = tempdir(name);
    let p = dir.join("shot.cr2");
    std::fs::write(&p, b"not a real raw").unwrap();
    let mut text = String::from("[fotella.edit:shot.cr2]\n");
    if let Some(line) = undo_line {
        text.push_str(&format!("\n{RAW_UNDO_HEADER}\n{line}\n"));
    }
    std::fs::write(sidecar_path(&dir), text).unwrap();
    (dir, p)
}

#[test]
fn q17_flagged_empty_v1_raw_does_not_promote() {
    let (_dir, p) = raw_with_sidecar("q17-flagged", Some(MALFORMED));
    let store = SidecarEdits::with_governor(governor());
    let record = store.load_record(&p).unwrap();
    match &record {
        StackRecord::V1(stack) => {
            assert!(stack.history_refusal().is_some(), "history not flagged");
            assert!(stack.is_empty());
        }
        other => panic!("a flagged empty V1 RAW must stay V1, got {other:?}"),
    }
}

#[test]
fn q17_save_through_the_store_leaves_the_history_bytes_identical() {
    let (dir, p) = raw_with_sidecar("q17-save", Some(MALFORMED));
    let store = SidecarEdits::with_governor(governor());
    let record = store.load_record(&p).unwrap();
    let before = read_sidecar(&dir);
    let undo_before = section_lines(&before, RAW_UNDO_HEADER);
    let redo_before = section_lines(&before, RAW_REDO_HEADER);
    assert_eq!(undo_before, vec![MALFORMED.to_owned()], "fixture: {before}");

    store.save_record(&p, &record).unwrap();
    let mid = read_sidecar(&dir);
    assert_eq!(
        section_lines(&mid, RAW_UNDO_HEADER),
        undo_before,
        "save_record changed the undo section:\n--- before ---\n{before}\n--- after ---\n{mid}"
    );
    assert_eq!(section_lines(&mid, RAW_REDO_HEADER), redo_before);

    if let StackRecord::V1(stack) = &record {
        store.save(&p, stack).unwrap();
        let after = read_sidecar(&dir);
        assert_eq!(
            section_lines(&after, RAW_UNDO_HEADER),
            undo_before,
            "save changed the undo section:\n--- before ---\n{before}\n--- after ---\n{after}"
        );
        assert_eq!(section_lines(&after, RAW_REDO_HEADER), redo_before);
    } else {
        panic!("a flagged empty V1 RAW must stay V1, got {record:?}");
    }
}

#[test]
fn q17_clean_empty_v1_raw_still_promotes() {
    for (name, undo) in [("q17-clean-none", None), ("q17-clean-empty", Some(""))] {
        let (_dir, p) = raw_with_sidecar(name, undo);
        let store = SidecarEdits::with_governor(governor());
        assert_eq!(
            store.load_record(&p).unwrap(),
            StackRecord::V3(FinalCropStack::empty_parity()),
            "{name}"
        );
    }
}
