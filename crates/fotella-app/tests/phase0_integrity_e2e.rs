//! Phase 0 integrity, end to end: work-order rows 0.1 to 0.4, driven through
//! the application's own sidecar store, RAW route, thumbnail loader and the
//! gallery's test harness, against real files in temp folders.
//!
//! Faults are real: the cutover's fault hook returns `Err` at the named
//! stage, and the save-failure wrapper makes `save` and `save_record` return
//! `Err` before the real store is called. Nothing here skips: a missing RAW
//! worker, fixture or corpus family panics with what to do about it.
//!
//! The RAW worker: `fotella_app::raw::worker_path()` looks for
//! `fotella-raw-worker` beside the test executable (`target/<profile>/deps`)
//! and one directory up (`target/<profile>`), or at `FOTELLA_RAW_WORKER`. The
//! worker is a binary of `fotella-image` behind its `rawler` feature, so
//! `cargo test -p fotella-app --test phase0_integrity_e2e` does not build it;
//! it is found only if a prior `scripts/build-app.sh` or
//! `cargo build -p fotella-image --features rawler --bin fotella-raw-worker`
//! placed it in `target/<profile>`. When it is absent the RAW tests fail with
//! that command.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use fotella_app::edits::SidecarEdits;
use fotella_app::raw::{worker_path, RawSources};
use fotella_app::sidecar::{
    cutover_folder, no_fault, Conflict, CutoverError, FaultHook, Stage, FOTELLA_SIDECAR,
    PICASA_SIDECAR,
};
use fotella_app::thumbs::ThumbLoader;
use fotella_core::MemoryGovernor;
use fotella_edit::{EditStack, Op, OpKind, StackRecord};
use fotella_ui::edit::{EditStore, MetadataChoice};
use fotella_ui::gallery::{self, Entry, Harness};
use iced::keyboard::key::Named;

const STAGES: [Stage; 4] = [
    Stage::Staged,
    Stage::Published,
    Stage::Verified,
    Stage::Complete,
];

fn governor() -> MemoryGovernor {
    fotella_core::PerformanceSettings::default()
        .memory_governor()
        .expect("the default settings make a governor")
}

fn tempdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("fotella-p0-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

fn tmp_files(dir: &Path) -> usize {
    std::fs::read_dir(dir)
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".tmp")
        })
        .count()
}

/// A small real PNG, a gradient so an exposure change is visible.
fn write_png(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    let img = image::RgbaImage::from_fn(48, 32, |x, y| {
        image::Rgba([(x * 4) as u8 + 40, (y * 5) as u8 + 30, 90, 255])
    });
    img.save_with_format(&p, image::ImageFormat::Png).unwrap();
    p
}

// ---------------------------------------------------------------- row 0.1

/// A Picasa sidecar holding Picasa-native keys (folder name, stars, a
/// caption, an album) and Fotella edit records for two photos: a current
/// version 1 record with its undo journal, and a version 2 record. CRLF, as
/// Picasa writes. Section names are `fotella_edit`'s (`fotella.edit:` and
/// `fotella.undo:`); the record text is the shape fotella-app's sidecar tests
/// use.
const PICASA_WITH_RECORDS: &str =
    "[Picasa]\r\nname=Trip\r\n[a.png]\r\nstar=yes\r\ncaption=hello\r\n\
[fotella.edit:a.png]\r\nexposure=0.5\r\n\
[fotella.undo:a.png]\r\n0=exposure:0.5:~\r\n\
[b.png]\r\nstar=yes\r\n\
[fotella.edit:b.png]\r\nexposure=1.5\r\nschema_version=2\r\nrender_version=2\r\n\
[fotella.undo:b.png]\r\n0=exposure:1.5:~\r\n\
[.album:x]\r\nname=Trip\r\ntoken=x\r\n";

/// The folder for row 0.1: three photos (one never edited) and the sidecar.
fn cutover_folder_fixture(name: &str) -> (PathBuf, Vec<PathBuf>) {
    let dir = tempdir(name);
    let photos = ["a.png", "b.png", "c.png"]
        .map(|n| write_png(&dir, n))
        .to_vec();
    std::fs::write(dir.join(PICASA_SIDECAR), PICASA_WITH_RECORDS).unwrap();
    (dir, photos)
}

fn records_of(photos: &[PathBuf]) -> Vec<StackRecord> {
    let store = SidecarEdits::with_governor(governor());
    photos
        .iter()
        .map(|p| store.load_record(p).unwrap())
        .collect()
}

/// Row 0.1. Acceptance: interrupt cutover, resume it, reopen the result,
/// confirm the records persist while `.picasa.ini` stays byte-identical.
///
/// For every stage, a real `save` through a store whose fault hook returns
/// `Err` at that stage interrupts the cutover. Everything is dropped; the
/// cutover is resumed with `cutover_folder(no_fault)`; a third, fresh store
/// reopens the folder and every record equals what the first store read out
/// of `.picasa.ini` before any cutover. The resumed `.fotella.ini` equals a
/// clean cutover's bytes, no temp file is left, and `.picasa.ini` equals its
/// snapshot after every step. A second resume variant resumes through a real
/// `save` on a fresh store instead.
#[test]
fn row_0_1_interrupted_cutover_resumes_and_records_persist_picasa_untouched() {
    // A clean cutover's bytes, the convergence target.
    let (reference, _) = cutover_folder_fixture("ref");
    cutover_folder(&reference, &no_fault).unwrap();
    let want = std::fs::read(reference.join(FOTELLA_SIDECAR)).unwrap();

    for stage in STAGES {
        for resume_by_save in [false, true] {
            let (dir, photos) = cutover_folder_fixture(&format!("c-{stage:?}-{resume_by_save}"));
            let picasa = std::fs::read(dir.join(PICASA_SIDECAR)).unwrap();
            let original = records_of(&photos);
            assert_eq!(std::fs::read(dir.join(PICASA_SIDECAR)).unwrap(), picasa);
            assert!(
                matches!(&original[0], StackRecord::V1(s) if s.get(OpKind::Exposure) == Some(Op::Exposure(0.5)))
            );
            assert!(
                matches!(&original[1], StackRecord::V2(f) if f.get(OpKind::Exposure) == Some(Op::Exposure(1.5)))
            );

            // Interrupt: a real save whose cutover fails at `stage`.
            {
                let hook: Arc<FaultHook> = Arc::new(move |s: Stage| {
                    if s == stage {
                        Err("injected".to_string())
                    } else {
                        Ok(())
                    }
                });
                let store = SidecarEdits::with_governor(governor()).with_fault(hook);
                let mut stack = EditStack::new();
                stack.set(Op::Exposure(0.25)).unwrap();
                let err = store.save(&photos[2], &stack).unwrap_err();
                assert!(
                    err.contains(&format!("stopped at {stage:?}: injected")),
                    "{stage:?}: {err}"
                );
                assert_eq!(
                    std::fs::read(dir.join(PICASA_SIDECAR)).unwrap(),
                    picasa,
                    "{stage:?} after fault"
                );
                if stage == Stage::Staged {
                    assert!(
                        !dir.join(FOTELLA_SIDECAR).exists(),
                        "nothing is published at Staged"
                    );
                    assert_eq!(
                        tmp_files(&dir),
                        1,
                        "the interrupted publish leaves its temp file"
                    );
                }
            }

            // Resume, with nothing of the first run alive.
            if resume_by_save {
                let store = SidecarEdits::with_governor(governor());
                // Saving the photo's own record back changes nothing in it.
                store.save_record(&photos[0], &original[0]).unwrap();
            } else {
                cutover_folder(&dir, &no_fault).unwrap();
            }
            assert_eq!(
                std::fs::read(dir.join(PICASA_SIDECAR)).unwrap(),
                picasa,
                "{stage:?} after resume"
            );
            assert_eq!(
                tmp_files(&dir),
                0,
                "{stage:?}: no temp file survives the resume"
            );
            if !resume_by_save {
                assert_eq!(
                    std::fs::read(dir.join(FOTELLA_SIDECAR)).unwrap(),
                    want,
                    "{stage:?}"
                );
            }
            let fotella = std::fs::read_to_string(dir.join(FOTELLA_SIDECAR)).unwrap();
            assert!(
                fotella.contains("[Fotella]\r\ncutover=complete"),
                "{fotella}"
            );
            assert!(
                !fotella.contains("star=")
                    && !fotella.contains("caption")
                    && !fotella.contains(".album")
            );

            // Reopen with a fresh store: every record is the original.
            let reopened = records_of(&photos);
            assert_eq!(
                reopened, original,
                "{stage:?} resume_by_save={resume_by_save}"
            );
            assert_eq!(
                std::fs::read(dir.join(PICASA_SIDECAR)).unwrap(),
                picasa,
                "{stage:?} after reopen"
            );
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }
    std::fs::remove_dir_all(&reference).unwrap();
}

/// Row 0.1, conflict clause. Acceptance: interrupt cutover, resume it, reopen
/// the result, confirm the records persist while `.picasa.ini` stays
/// byte-identical. A folder whose `.picasa.ini` holds a current and a legacy
/// edit section for one photo with different payloads refuses: the save
/// fails naming the photo, and nothing is written.
#[test]
fn row_0_1_a_conflicting_folder_refuses_and_writes_nothing() {
    let dir = tempdir("conflict");
    let photo = write_png(&dir, "a.png");
    let picasa = "[a.png]\r\nstar=yes\r\n[fotella.edit:a.png]\r\nexposure=1\r\n[grainfold.edit:a.png]\r\nexposure=2\r\n";
    std::fs::write(dir.join(PICASA_SIDECAR), picasa).unwrap();
    let files = std::fs::read_dir(&dir).unwrap().count();
    let store = SidecarEdits::with_governor(governor());
    let mut stack = EditStack::new();
    stack.set(Op::Exposure(0.25)).unwrap();
    let err = store.save(&photo, &stack).unwrap_err();
    assert!(err.contains("conflict") && err.contains("a.png"), "{err}");
    assert_eq!(
        cutover_folder(&dir, &no_fault).unwrap_err(),
        CutoverError::Conflict(vec![Conflict::LegacyAndCurrent {
            photo: "a.png".into(),
            kind: "edit"
        }])
    );
    assert!(!dir.join(FOTELLA_SIDECAR).exists());
    assert_eq!(
        std::fs::read_dir(&dir).unwrap().count(),
        files,
        "nothing else written"
    );
    assert_eq!(
        std::fs::read(dir.join(PICASA_SIDECAR)).unwrap(),
        picasa.as_bytes()
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

// ------------------------------------------------------------ rows 0.2, 0.3

/// The real sidecar store, with an injected save failure: while `fail` is
/// set, `save` and `save_record` return `Err` before the store is called.
/// Every other method delegates.
struct Failing {
    inner: SidecarEdits,
    fail: AtomicBool,
}

impl Failing {
    fn new() -> Arc<Failing> {
        Arc::new(Failing {
            inner: SidecarEdits::with_governor(governor()),
            fail: AtomicBool::new(false),
        })
    }
    fn fail(&self, on: bool) {
        self.fail.store(on, Ordering::SeqCst);
    }
    fn check(&self) -> Result<(), String> {
        if self.fail.load(Ordering::SeqCst) {
            Err("injected save failure".to_string())
        } else {
            Ok(())
        }
    }
}

impl EditStore for Failing {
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

/// Picasa-native keys only, so the byte-identity check has a real file.
const PICASA_NATIVE: &str = "[Picasa]\r\nname=Saves\r\n[b.png]\r\nstar=yes\r\ncaption=kept\r\n";

/// Three real PNGs and a Picasa sidecar, and a gallery config over them
/// wired as main.rs wires it (one governor, the thumbnail loader, the
/// display path).
fn three_photo_folder(
    name: &str,
    store: Arc<dyn EditStore>,
) -> (PathBuf, Vec<PathBuf>, gallery::Config) {
    let dir = tempdir(name);
    let photos: Vec<PathBuf> = ["a.png", "b.png", "c.png"]
        .iter()
        .map(|n| write_png(&dir, n))
        .collect();
    std::fs::write(dir.join(PICASA_SIDECAR), PICASA_NATIVE).unwrap();
    let work = tempdir(&format!("{name}-work"));
    let g = governor();
    let loader = Arc::new(
        ThumbLoader::open_with_governor(&work.join("thumbs"), gallery::THUMB_EDGE, g.clone())
            .unwrap(),
    );
    let config = config_for(&photos, loader, store, g);
    (dir, photos, config)
}

fn config_for(
    photos: &[PathBuf],
    loader: Arc<ThumbLoader>,
    edits: Arc<dyn EditStore>,
    governor: MemoryGovernor,
) -> gallery::Config {
    gallery::Config {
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
        edits,
        workers: 1,
        smoke: false,
        root: None,
        edit_script: Vec::new(),
        prefs_path: None,
        performance: gallery::Performance::default(),
        window: None,
        snapshot: None,
        display: Some(fotella_ui::display::DisplayConfig {
            governor,
            source: Arc::from(fotella_image::display::platform_source()),
            gpu: Err("the test opens no GPU device".to_string()),
        }),
    }
}

/// The exposure a fresh store reads from disk for `photo`.
fn exposure_on_disk(photo: &Path) -> Option<Op> {
    match SidecarEdits::with_governor(governor())
        .load_record(photo)
        .unwrap()
    {
        StackRecord::V1(s) => s.get(OpKind::Exposure),
        StackRecord::V2(f) => f.get(OpKind::Exposure),
        StackRecord::V3(f) => f.get(OpKind::Exposure),
    }
}

/// Row 0.2. Acceptance: inject a save failure and confirm arrow and Escape
/// cannot navigate until retry or discard resolves the dirty state.
#[test]
fn row_0_2_a_failed_save_blocks_arrows_and_escape_until_retry_or_discard() {
    let store = Failing::new();
    let (dir, photos, config) = three_photo_folder("nav", store.clone());
    let picasa = std::fs::read(dir.join(PICASA_SIDECAR)).unwrap();
    let mut h = Harness::new(config);
    h.open(1);
    assert_eq!(h.lightbox_index(), Some(1));

    // Round 1: fail, then Retry.
    store.fail(true);
    h.set_exposure(0.5);
    assert!(h.is_dirty(), "the refused save is held: {}", h.status());
    for named in [Named::ArrowLeft, Named::ArrowRight, Named::Escape] {
        h.key(named);
        assert_eq!(h.lightbox_index(), Some(1), "{named:?} must not navigate");
        assert!(h.is_dirty(), "{named:?} keeps the dirty state");
    }
    assert_eq!(
        exposure_on_disk(&photos[1]),
        None,
        "the refused edit is not on disk"
    );
    assert_eq!(std::fs::read(dir.join(PICASA_SIDECAR)).unwrap(), picasa);
    store.fail(false);
    h.retry();
    assert!(!h.is_dirty(), "{}", h.status());
    assert_eq!(h.saved_exposure_live(), Some(0.5));
    assert_eq!(
        exposure_on_disk(&photos[1]),
        Some(Op::Exposure(0.5)),
        "a fresh store sees the retried save"
    );
    assert_eq!(std::fs::read(dir.join(PICASA_SIDECAR)).unwrap(), picasa);

    // Round 2: fail, then Discard.
    store.fail(true);
    h.set_exposure(0.9);
    assert!(h.is_dirty());
    for named in [Named::ArrowLeft, Named::ArrowRight, Named::Escape] {
        h.key(named);
        assert_eq!(h.lightbox_index(), Some(1), "{named:?} must not navigate");
        assert!(h.is_dirty(), "{named:?}");
    }
    h.discard();
    assert!(!h.is_dirty());
    assert_eq!(
        h.saved_exposure_live(),
        Some(0.5),
        "discard reverts to the last saved value"
    );
    assert_eq!(h.exposure_shown(), Some(0.5));
    assert_eq!(
        exposure_on_disk(&photos[1]),
        Some(Op::Exposure(0.5)),
        "the discarded edit never reached disk"
    );
    store.fail(false);
    h.key(Named::ArrowRight);
    assert_eq!(
        h.lightbox_index(),
        Some(2),
        "ArrowRight navigates once resolved"
    );
    assert_eq!(std::fs::read(dir.join(PICASA_SIDECAR)).unwrap(), picasa);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Row 0.3. Acceptance: inject a failed save, invoke window close and menu
/// Exit, confirm both require retry or discard before exit. Both entry
/// points are run with both resolutions.
#[test]
fn row_0_3_window_close_and_menu_exit_wait_for_retry_or_discard() {
    for (via_menu, retry) in [(true, true), (false, false), (true, false), (false, true)] {
        let store = Failing::new();
        let (dir, photos, config) =
            three_photo_folder(&format!("exit-{via_menu}-{retry}"), store.clone());
        let picasa = std::fs::read(dir.join(PICASA_SIDECAR)).unwrap();
        let mut h = Harness::new(config);
        h.open(1);
        store.fail(true);
        h.set_exposure(0.5);
        assert!(h.is_dirty(), "{}", h.status());
        if via_menu {
            h.menu_exit();
        } else {
            h.window_close();
        }
        assert!(
            !h.exit_issued(),
            "menu={via_menu}: the exit waits for the choice"
        );
        assert!(h.is_dirty(), "menu={via_menu}");
        if retry {
            store.fail(false);
            h.retry();
            assert_eq!(
                exposure_on_disk(&photos[1]),
                Some(Op::Exposure(0.5)),
                "saved before exit"
            );
        } else {
            h.discard();
            assert_eq!(exposure_on_disk(&photos[1]), None, "discarded, not saved");
        }
        assert!(
            h.exit_issued(),
            "menu={via_menu} retry={retry}: the choice completes the exit"
        );
        assert_eq!(std::fs::read(dir.join(PICASA_SIDECAR)).unwrap(), picasa);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

// ---------------------------------------------------------------- row 0.4

// DNG and RAF need a RAW corpus named by FOTELLA_RAW_CORPUS. Those rows are
// ignored by default so this target is green on CI and the Windows VM, where no
// corpus exists. Run them with:
// FOTELLA_RAW_CORPUS=<dir> cargo test -p fotella-app --test phase0_integrity_e2e -- --include-ignored
// The CR2 rows use a committed fixture and always run.

/// The worker's decode counter is process-wide: RAW tests run one at a time.
fn raw_serial() -> MutexGuard<'static, ()> {
    static SERIAL: Mutex<()> = Mutex::new(());
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

fn worker() -> PathBuf {
    let w = worker_path();
    assert!(
        w.is_file(),
        "no fotella-raw-worker at {}; build it first with scripts/build-app.sh or \
         `cargo build -p fotella-image --features rawler --bin fotella-raw-worker` (or set FOTELLA_RAW_WORKER)",
        w.display()
    );
    w
}

fn files_under(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("cannot list {}: {e}", dir.display()))
    {
        let p = e.unwrap().path();
        if p.is_dir() {
            files_under(&p, out);
        } else {
            out.push(p);
        }
    }
}

/// The RAW input for `family`: the committed CR2 fixture, or the smallest
/// file of that extension in the directory named by FOTELLA_RAW_CORPUS.
/// Panics if the variable is unset or the file is missing; there is no
/// machine-specific fallback.
fn raw_input(family: &str) -> PathBuf {
    if family == "cr2" {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/raw/eos20d-raw.cr2");
        assert!(p.is_file(), "the CR2 fixture is missing: {}", p.display());
        return p;
    }
    let corpus = std::env::var_os("FOTELLA_RAW_CORPUS").map(PathBuf::from).unwrap_or_else(|| {
        panic!("FOTELLA_RAW_CORPUS is not set; it must point to a corpus directory holding .dng and .raf files")
    });
    assert!(
        corpus.is_dir(),
        "the RAW corpus {} is not a directory; set FOTELLA_RAW_CORPUS to the corpus holding .dng and .raf files",
        corpus.display()
    );
    let mut all = Vec::new();
    files_under(&corpus, &mut all);
    let pick = all
        .into_iter()
        .filter(|p| {
            p.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case(family))
        })
        .min_by_key(|p| std::fs::metadata(p).map(|m| m.len()).unwrap_or(u64::MAX))
        .unwrap_or_else(|| panic!("the RAW corpus {} has no .{family} file", corpus.display()));
    println!(
        "{family}: {} ({} bytes)",
        pick.display(),
        std::fs::metadata(&pick).unwrap().len()
    );
    pick
}

/// One app instance over `photo`: governor, RAW route, loader and store wired
/// as main.rs wires them.
struct App {
    edits: Arc<SidecarEdits>,
    config: gallery::Config,
}

fn app(photo: &Path, work: &Path) -> App {
    let g = governor();
    let raw = Arc::new(RawSources::new(worker(), g.clone()));
    let loader = Arc::new(
        ThumbLoader::open_with_governor(&work.join("thumbs"), gallery::THUMB_EDGE, g.clone())
            .unwrap()
            .with_raw(raw.clone()),
    );
    let edits = Arc::new(SidecarEdits::with_governor(g.clone()).with_raw(raw));
    let config = config_for(&[photo.to_path_buf()], loader, edits.clone(), g);
    App { edits, config }
}

/// A fresh album holding a copy of the `family` input.
fn album_with(family: &str, tag: &str) -> (PathBuf, PathBuf, PathBuf) {
    let src = raw_input(family);
    let album = tempdir(&format!("raw-{family}-{tag}"));
    let photo = album.join(src.file_name().unwrap());
    std::fs::copy(&src, &photo).unwrap();
    let work = tempdir(&format!("raw-{family}-{tag}-work"));
    (album, work, photo)
}

/// Edit at 1.0 stop, restart, and confirm the version 2 record reopens
/// editable with the exposure from disk. Returns the album, work dir, photo.
fn edit_and_restart(family: &str, tag: &str) -> (PathBuf, PathBuf, PathBuf) {
    let (album, work, photo) = album_with(family, tag);
    {
        let a = app(&photo, &work);
        let mut h = Harness::new(a.config.clone());
        h.open(0);
        assert!(
            h.record_is_v2_editable(),
            "{family}: the RAW opens as an editable V2 record: {}",
            h.status()
        );
        h.set_exposure(1.0);
        assert!(
            !h.is_dirty(),
            "{family}: the save succeeded: {}",
            h.status()
        );
        assert_eq!(h.saved_exposure_live(), Some(1.0));
    }
    // RESTART: harness, store, RAW route and loader are all dropped above.
    let a = app(&photo, &work);
    let mut h = Harness::new(a.config.clone());
    h.open(0);
    assert!(
        h.record_is_v2_editable(),
        "{family}: reopened V2 record is editable: {}",
        h.status()
    );
    assert_eq!(
        h.saved_exposure_live(),
        Some(1.0),
        "{family}: the exposure came back from disk"
    );
    match a.edits.load_record(&photo).unwrap() {
        StackRecord::V2(f) => {
            assert_eq!(f.get(OpKind::Exposure), Some(Op::Exposure(1.0)), "{family}")
        }
        other => panic!("{family}: the saved record is not version 2: {other:?}"),
    }
    (album, work, photo)
}

/// Row 0.4, edit-and-restart clause. Acceptance: for CR2, DNG, and RAF, edit
/// and restart, reopen the V2 record as editable, then pass preview-to-export
/// pixel checks. This test covers edit, restart, reopen editable, a
/// headless V2 preview of the saved record, and a full-resolution export
/// that decodes; the pixel check is the next test.
fn restart_and_export(family: &str) {
    let _serial = raw_serial();
    let (album, work, photo) = edit_and_restart(family, "restart");
    let a = app(&photo, &work);
    let preview = gallery::preview_headless(a.config.clone(), 0)
        .unwrap_or_else(|e| panic!("{family}: the V2 preview did not render: {e}"));
    assert!(preview.base.width > 0 && preview.base.height > 0);
    let out = a.edits.export_saved(&photo, MetadataChoice::Strip).unwrap();
    let written = fotella_image::decode_file(&out).unwrap();
    println!(
        "{family}: export {} is {} x {}",
        out.display(),
        written.width,
        written.height
    );
    assert!(written.width > 0 && written.height > 0);
    let _ = std::fs::remove_dir_all(&album);
    let _ = std::fs::remove_dir_all(&work);
}

#[test]
fn row_0_4_cr2_edit_restart_reopen_v2_editable_and_export() {
    restart_and_export("cr2");
}

#[test]
#[ignore = "needs FOTELLA_RAW_CORPUS; run with --include-ignored"]
fn row_0_4_dng_edit_restart_reopen_v2_editable_and_export() {
    restart_and_export("dng");
}

#[test]
#[ignore = "needs FOTELLA_RAW_CORPUS; run with --include-ignored"]
fn row_0_4_raf_edit_restart_reopen_v2_editable_and_export() {
    restart_and_export("raf");
}

/// Mean absolute error over RGB, 0-255 scale, after resizing `export` to the
/// preview's size with a triangle filter. Fails if the aspect ratios differ
/// by more than one pixel.
fn mae(preview: (u32, u32, &[u8]), export: &fotella_image::DecodedImage) -> f64 {
    let (pw, ph, prgba) = preview;
    let scaled_h = (f64::from(export.height) * f64::from(pw) / f64::from(export.width)).round();
    assert!(
        (scaled_h - f64::from(ph)).abs() <= 1.0,
        "aspect ratios differ: preview {pw} x {ph}, export {} x {}",
        export.width,
        export.height
    );
    let img = image::RgbaImage::from_raw(export.width, export.height, export.rgba.clone()).unwrap();
    let small = image::imageops::resize(&img, pw, ph, image::imageops::FilterType::Triangle);
    let mut sum = 0u64;
    // [claude-code 2026-10-31] as_chunks::<4> (clippy::chunks_exact_to_as_chunks)
    for (a, b) in small
        .as_raw()
        .as_chunks::<4>()
        .0
        .iter()
        .zip(prgba.as_chunks::<4>().0.iter())
    {
        for c in 0..3 {
            sum += u64::from(a[c].abs_diff(b[c]));
        }
    }
    sum as f64 / (f64::from(pw) * f64::from(ph) * 3.0)
}

/// The edited preview's rendered sRGB pixels: the stage image the render job
/// produced, before the display transform, as `HeadlessPreview::rendered`.
fn preview_pixels(preview: &gallery::HeadlessPreview) -> (u32, u32, Vec<u8>) {
    let p = preview;
    (p.rendered.width, p.rendered.height, p.rendered.rgba.clone())
}

/// Row 0.4, pixel clause, one family. Acceptance: for CR2, DNG, and RAF, edit
/// and restart, reopen the V2 record as editable, then pass preview-to-export
/// pixel checks. Edited preview vs edited export must have MAE <= 4.0; the
/// positive control, edited preview vs an unedited export of the same photo,
/// must have MAE >= 12.0.
fn pixel_check(family: &str) {
    let _serial = raw_serial();
    let (album, work, photo) = edit_and_restart(family, "pixels");
    let a = app(&photo, &work);
    let preview = gallery::preview_headless(a.config.clone(), 0)
        .unwrap_or_else(|e| panic!("{family}: the V2 preview did not render: {e}"));
    let edited =
        fotella_image::decode_file(a.edits.export_saved(&photo, MetadataChoice::Strip).unwrap())
            .unwrap();
    // The control: the same RAW, unedited, in a fresh album.
    let (c_album, c_work, c_photo) = album_with(family, "control");
    let c = app(&c_photo, &c_work);
    let unedited = fotella_image::decode_file(
        c.edits
            .export_saved(&c_photo, MetadataChoice::Strip)
            .unwrap(),
    )
    .unwrap();
    let (pw, ph, prgba) = preview_pixels(&preview);
    let check = mae((pw, ph, &prgba), &edited);
    let control = mae((pw, ph, &prgba), &unedited);
    println!("{family}: MAE edited preview vs edited export {check:.3}; control vs unedited export {control:.3}");
    assert!(
        control >= 12.0,
        "{family}: the control does not separate: {control:.3}"
    );
    assert!(
        check <= 4.0,
        "{family}: preview and export differ: {check:.3}"
    );
    for d in [&album, &work, &c_album, &c_work] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn row_0_4_preview_to_export_pixel_check_cr2() {
    pixel_check("cr2");
}

#[test]
#[ignore = "needs FOTELLA_RAW_CORPUS; run with --include-ignored"]
fn row_0_4_preview_to_export_pixel_check_dng() {
    pixel_check("dng");
}

#[test]
#[ignore = "needs FOTELLA_RAW_CORPUS; run with --include-ignored"]
fn row_0_4_preview_to_export_pixel_check_raf() {
    pixel_check("raf");
}

// Render rows from docs/reviews/2026-10-30-phase0-render-cases.md (codex 2026-10-30).

/// The names in `dir`, sorted, so a before and after listing can be compared.
fn listing(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// Row 0.5a. Acceptance: a V1 export under a governor below the decode plus
/// render peak is refused, and no export file or new export directory exists.
#[test]
fn v1_export_low_memory_refuses_without_partial() {
    let dir = tempdir("v1-lowmem");
    let photo = write_png(&dir, "a.png");
    let mut stack = EditStack::new();
    stack.set(Op::Exposure(0.5)).unwrap();
    let before = listing(&dir);

    let store = SidecarEdits::with_governor(MemoryGovernor::new(4096).unwrap());
    let err = store
        .export(&photo, &stack, MetadataChoice::Strip)
        .expect_err("a governor below the peak must refuse the export");
    println!("v1 low-memory refusal: {err}");
    assert!(!err.is_empty(), "the refusal carries a message");
    // The photo itself decodes under a roomy governor, so the refusal above
    // is the budget and not an unrelated decode failure.
    assert!(
        fotella_image::decode_file(&photo).is_ok(),
        "the fixture decodes when memory is not the limit"
    );
    assert!(
        err.contains("exceeds the") && err.contains("byte budget"),
        "the refusal is the typed memory budget error: {err}"
    );
    assert_eq!(
        listing(&dir),
        before,
        "a refused export creates no path: {err}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// Row 0.5b. Acceptance: with room, the exported bytes equal the frozen V1
/// render of the same decode, and the governor returns to zero afterwards.
#[test]
fn v1_export_lease_preserves_bytes() {
    let dir = tempdir("v1-lease");
    let photo = write_png(&dir, "a.png");
    let mut stack = EditStack::new();
    stack.set(Op::Exposure(0.5)).unwrap();

    let governor = MemoryGovernor::new(1 << 30).unwrap();
    let store = SidecarEdits::with_governor(governor.clone());
    let out = store.export(&photo, &stack, MetadataChoice::Strip).unwrap();
    let got = fotella_image::decode_file(&out).unwrap();

    let d = fotella_image::decode_file(&photo).unwrap();
    let source_id = fotella_edit::source_fingerprint(&photo).unwrap_or(0);
    let (w, h, rgba) = fotella_edit::apply(&stack, d.width, d.height, &d.rgba, source_id);
    let (w2, h2, rgba2) =
        fotella_edit::render::apply(&stack, d.width, d.height, &d.rgba, source_id);
    assert_eq!(
        (w, h, &rgba),
        (w2, h2, &rgba2),
        "the two frozen entry points agree"
    );
    assert_eq!((got.width, got.height), (w, h));
    assert_eq!(got.rgba, rgba, "the export is the frozen V1 render");
    assert_eq!(
        governor.snapshot().active_bytes,
        0,
        "both leases are released"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// A version 2 record holding a crop and a nonzero straighten, the
/// pre-migration shape whose crop sits in the pre-straighten frame.
fn crop_straighten_v2() -> StackRecord {
    StackRecord::V2(
        fotella_edit::FloatStack::from_ops([
            Op::Crop(fotella_edit::CropRect {
                x: 0.1,
                y: 0.1,
                w: 0.6,
                h: 0.6,
            }),
            Op::Straighten(5.0),
        ])
        .unwrap(),
    )
}

/// Row 0.7b. Acceptance: the explicit crop and straighten migration yields a
/// V3 record, survives a reopen, and a second migration and save is byte-stable.
#[test]
fn crop_straighten_migration_is_idempotent() {
    let dir = tempdir("migrate");
    let photo = write_png(&dir, "a.png");
    let picasa = dir.join(PICASA_SIDECAR);
    std::fs::write(&picasa, PICASA_NATIVE).unwrap();
    let picasa_before = std::fs::read(&picasa).unwrap();

    let store = SidecarEdits::with_governor(governor());
    let migrated = fotella_edit::migrate_final_crop(&crop_straighten_v2(), 48, 32).unwrap();
    assert!(
        matches!(migrated, StackRecord::V3(_)),
        "first migration yields V3"
    );
    let crop_of_v2 = match crop_straighten_v2() {
        StackRecord::V2(s) => match s.get(fotella_edit::OpKind::Crop) {
            Some(Op::Crop(r)) => r,
            other => panic!("the V2 input holds a crop, got {other:?}"),
        },
        _ => unreachable!("the fixture is V2"),
    };
    let crop_of_v3 = |record: &StackRecord| match record {
        StackRecord::V3(s) => match s.get(fotella_edit::OpKind::Crop) {
            Some(Op::Crop(r)) => r,
            other => panic!("the V3 record holds a crop, got {other:?}"),
        },
        _ => panic!("expected a V3 record"),
    };
    let mapped = crop_of_v3(&migrated);
    assert_ne!(mapped, crop_of_v2, "the first migration mapped the crop");
    store.save_record(&photo, &migrated).unwrap();
    let first = std::fs::read(dir.join(FOTELLA_SIDECAR)).unwrap();

    let fresh = SidecarEdits::with_governor(governor());
    let reopened = fresh.load_record(&photo).unwrap();
    assert!(
        matches!(reopened, StackRecord::V3(_)),
        "the reopened record is V3"
    );
    let again = fotella_edit::migrate_final_crop(&reopened, 48, 32).unwrap();
    assert_eq!(
        crop_of_v3(&again),
        mapped,
        "a second migration leaves the mapped crop unchanged"
    );
    fresh.save_record(&photo, &again).unwrap();
    let second = std::fs::read(dir.join(FOTELLA_SIDECAR)).unwrap();
    assert_eq!(first, second, "a second migration and save is byte-stable");
    assert_eq!(
        std::fs::read(&picasa).unwrap(),
        picasa_before,
        ".picasa.ini is untouched"
    );
    std::fs::remove_dir_all(&dir).ok();
}

// ---------------------------------------------------------------- row 0.6

/// A record's film grain at a fixed seed, so two renders of the same photo
/// differ only by the source identity the renderer mixes in.
fn grain(seed: u64) -> Op {
    Op::FilmGrain(fotella_edit::FilmGrain::new(0.8, seed).unwrap())
}

/// Row 0.6a. Acceptance: a saved V2 film-grain edit exports the same bytes
/// after its folder moves, because the record selects the content-derived
/// identity, which the move does not change.
#[test]
fn saved_grain_survives_folder_move() {
    let root = tempdir("grain-move");
    let before_dir = root.join("before");
    std::fs::create_dir_all(&before_dir).unwrap();
    let photo = write_png(&before_dir, "a.png");
    let record = StackRecord::V2(fotella_edit::FloatStack::from_ops([grain(0x5eed)]).unwrap());
    SidecarEdits::with_governor(governor())
        .save_record(&photo, &record)
        .unwrap();
    let id_before =
        fotella_edit::source_identity(&record, &photo).expect("the photo has an identity");
    let first = SidecarEdits::with_governor(governor())
        .export_saved(&photo, MetadataChoice::Strip)
        .unwrap();
    let first = fotella_image::decode_file(&first).unwrap();

    // Move the folder without touching its bytes, then reopen from a fresh
    // store, as a restart after the move would.
    let after_dir = root.join("after");
    std::fs::rename(&before_dir, &after_dir).unwrap();
    let moved = after_dir.join("a.png");
    let fresh = SidecarEdits::with_governor(governor());
    let reopened = fresh.load_record(&moved).unwrap();
    assert!(
        matches!(reopened, StackRecord::V2(_)),
        "the moved record reopens as V2"
    );
    let id_after =
        fotella_edit::source_identity(&reopened, &moved).expect("the moved photo has an identity");
    assert_eq!(
        id_after, id_before,
        "the record-selected identity survives the move"
    );
    assert_ne!(
        fotella_edit::source_fingerprint(&moved),
        fotella_edit::source_fingerprint(&photo),
        "the path-derived fingerprint does change, so the move is a real test"
    );
    let out = std::fs::read_dir(&after_dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_dir())
        .collect::<Vec<_>>();
    for d in out {
        std::fs::remove_dir_all(d).unwrap();
    }
    let second = fresh.export_saved(&moved, MetadataChoice::Strip).unwrap();
    let second = fotella_image::decode_file(&second).unwrap();
    assert_eq!((second.width, second.height), (first.width, first.height));
    assert!(
        second.rgba == first.rgba,
        "the grain bytes survive the folder move"
    );
    let plain = fotella_image::decode_file(&moved).unwrap();
    assert!(plain.rgba != second.rgba, "the grain changes the render");
    std::fs::remove_dir_all(&root).ok();
}

/// Row 0.6b. Acceptance: a pre-migration V1 film-grain record reopens as V1
/// and exports the frozen V1 bytes, grain seeded by the path-derived identity.
#[test]
fn legacy_v1_grain_bytes_stay_frozen() {
    let dir = tempdir("v1-grain");
    let photo = write_png(&dir, "a.png");
    let mut stack = EditStack::new();
    stack.set(grain(0x5eed)).unwrap();
    SidecarEdits::with_governor(governor())
        .save(&photo, &stack)
        .unwrap();
    let sidecar_before = std::fs::read(dir.join(FOTELLA_SIDECAR)).unwrap();

    let fresh = SidecarEdits::with_governor(governor());
    let record = fresh.load_record(&photo).unwrap();
    let StackRecord::V1(reopened) = &record else {
        panic!("the legacy record reopens as V1, got {record:?}");
    };
    let id = fotella_edit::source_identity(&record, &photo);
    assert_eq!(
        id,
        fotella_edit::source_fingerprint(&photo),
        "V1 selects the path-derived identity"
    );
    let out = fresh.export_saved(&photo, MetadataChoice::Strip).unwrap();
    let got = fotella_image::decode_file(&out).unwrap();

    let d = fotella_image::decode_file(&photo).unwrap();
    let (w, h, frozen) = fotella_edit::apply(reopened, d.width, d.height, &d.rgba, id.unwrap_or(0));
    assert_eq!((got.width, got.height), (w, h));
    assert!(
        got.rgba == frozen,
        "the export is the frozen V1 byte vector"
    );
    assert!(frozen != d.rgba, "the grain changes the render");
    assert_eq!(
        std::fs::read(dir.join(FOTELLA_SIDECAR)).unwrap(),
        sidecar_before,
        "the V1 record is not rewritten"
    );
    std::fs::remove_dir_all(&dir).ok();
}

// ---------------------------------------------------------------- row 0.7a

/// Row 0.7a. Acceptance: a migrated V3 crop and straighten record reopens
/// from a fresh store; preview and export are each byte-stable across the
/// reopen and share the final frame, whose four corners are opaque. The
/// cross-path colour comparison lives in row 0.4.
#[test]
fn crop_straighten_reopens_with_final_crop() {
    let dir = tempdir("v3-reopen");
    let photo = write_png(&dir, "a.png");
    let migrated = fotella_edit::migrate_final_crop(&crop_straighten_v2(), 48, 32).unwrap();

    // Preview: the planned path over the decoded photo, as the gallery runs it.
    let preview_of = |record: &StackRecord| -> (u32, u32, Vec<u8>) {
        let g = MemoryGovernor::new(1 << 30).unwrap();
        let d = fotella_image::decode_file(&photo).unwrap();
        let mut source =
            fotella_image::tiled::Srgb8TileSource::new(d.width, d.height, &d.rgba).unwrap();
        let work = fotella_edit::FloatWork {
            record,
            source: &source,
            retained_bytes: 0,
            interactive: true,
            export: None,
            available_temporary_bytes: 0,
        };
        let plan = fotella_edit::plan_float_work(&work, &g).unwrap();
        let source_id = fotella_edit::source_identity(record, &photo).unwrap_or(0);
        let done =
            fotella_edit::execute_plan(record, &plan, &mut source, source_id, &g, None).unwrap();
        let fotella_edit::Output::Image(leased) = done.output else {
            panic!("an interactive plan renders a contiguous frame");
        };
        let (w, h) = (leased.image().width(), leased.image().height());
        let rgba = leased.image().to_srgb8();
        drop(leased);
        (w, h, rgba)
    };

    let (pre_pw, pre_ph, pre_preview) = preview_of(&migrated);
    let store = SidecarEdits::with_governor(governor());
    store.save_record(&photo, &migrated).unwrap();
    let out_before = store.export_saved(&photo, MetadataChoice::Strip).unwrap();
    let exported_before = fotella_image::decode_file(&out_before).unwrap();

    let fresh = SidecarEdits::with_governor(governor());
    let record = fresh.load_record(&photo).unwrap();
    assert!(
        matches!(record, StackRecord::V3(_)),
        "the reopened record is V3"
    );
    assert_eq!(record, migrated, "the reopened record is the saved one");

    let (pw, ph, preview) = preview_of(&record);
    // The export name is the first free `-fotella` slot, so the second
    // export lands beside the first rather than over it.
    let out = fresh.export_saved(&photo, MetadataChoice::Strip).unwrap();
    assert_ne!(
        out, out_before,
        "the two exports are written to distinct paths"
    );
    let exported = fotella_image::decode_file(&out).unwrap();

    assert_eq!(
        (pw, ph),
        (pre_pw, pre_ph),
        "the preview frame is stable across the reopen"
    );
    assert!(
        preview == pre_preview,
        "the preview bytes are stable across the reopen"
    );
    assert_eq!(
        (exported.width, exported.height),
        (exported_before.width, exported_before.height),
        "the export frame is stable across the reopen"
    );
    assert!(
        exported.rgba == exported_before.rgba,
        "the export bytes are stable across the reopen"
    );
    assert_eq!(
        (exported.width, exported.height),
        (pw, ph),
        "preview and export share the final frame"
    );
    assert!(
        pw < 48 && ph < 32,
        "the final crop shrinks the frame: {pw}x{ph}"
    );
    for (x, y) in [(0, 0), (pw - 1, 0), (0, ph - 1), (pw - 1, ph - 1)] {
        let a = exported.rgba[((y * pw + x) * 4 + 3) as usize];
        assert_eq!(a, 255, "final-crop corner ({x}, {y}) is opaque");
        let a = preview[((y * pw + x) * 4 + 3) as usize];
        assert_eq!(a, 255, "preview corner ({x}, {y}) is opaque");
    }
    std::fs::remove_dir_all(&dir).ok();
}

// ---------------------------------------------------------------- row 0.8

/// A one-photo gallery whose Delete moves into `bin` under the same folder.
fn trash_gallery(name: &str) -> (PathBuf, PathBuf, PathBuf, Harness) {
    let dir = tempdir(name);
    let photo = write_png(&dir, "a.png");
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let work = tempdir(&format!("{name}-work"));
    let g = governor();
    let loader = Arc::new(
        ThumbLoader::open_with_governor(&work.join("thumbs"), gallery::THUMB_EDGE, g.clone())
            .unwrap(),
    );
    let store: Arc<dyn EditStore> = Arc::new(SidecarEdits::with_governor(g.clone()));
    let mut h = Harness::new(config_for(std::slice::from_ref(&photo), loader, store, g));
    h.trash_into(bin.clone());
    (dir, photo, bin.join("a.png"), h)
}

/// Row 0.8a. Acceptance: restoring onto a destination that now exists fails,
/// both files keep their bytes, and the gallery keeps the undo entry.
#[test]
fn restore_conflict_keeps_both_files_and_undo() {
    let (dir, photo, trashed, mut h) = trash_gallery("restore-conflict");
    let source_bytes = std::fs::read(&photo).unwrap();
    h.trash(0);
    assert!(
        !photo.exists() && trashed.exists(),
        "the photo moved to the bin"
    );
    assert_eq!(h.undo_len(), 1);
    std::fs::write(&photo, b"a different file now lives here").unwrap();
    let dest_bytes = std::fs::read(&photo).unwrap();

    let err = h
        .undo_restore()
        .expect_err("restore over an existing file must fail");
    println!("restore conflict: {err}");
    assert_eq!(
        std::fs::read(&trashed).unwrap(),
        source_bytes,
        "the trashed file keeps its bytes"
    );
    assert_eq!(
        std::fs::read(&photo).unwrap(),
        dest_bytes,
        "the destination keeps its bytes"
    );
    assert_eq!(h.undo_len(), 1, "the undo entry is kept");
    std::fs::remove_dir_all(&dir).ok();
}

/// Row 0.8b. Acceptance: with the destination absent, restore moves the file
/// back once, bytes intact, and consumes the undo entry.
#[test]
fn restore_success_consumes_undo() {
    let (dir, photo, trashed, mut h) = trash_gallery("restore-ok");
    let source_bytes = std::fs::read(&photo).unwrap();
    h.trash(0);
    assert!(
        !photo.exists() && trashed.exists(),
        "the photo moved to the bin"
    );
    assert_eq!(h.undo_len(), 1);

    h.undo_restore()
        .expect("restore to an absent destination succeeds");
    assert_eq!(
        std::fs::read(&photo).unwrap(),
        source_bytes,
        "the destination has the source bytes"
    );
    assert!(!trashed.exists(), "the trashed source is gone");
    assert_eq!(h.undo_len(), 0, "the undo entry is consumed");
    std::fs::remove_dir_all(&dir).ok();
}
