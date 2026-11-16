//! WI-10: a damaged or newer library index never stops the window from
//! opening. These call the startup function directly; no window is built.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use fotella_app::index_recovery::{
    open_or_rebuild_index, open_or_rebuild_index_with, rebuild_after_newer, IndexStartup,
    RecoveryFaults,
};
use fotella_app::library_ui::LibraryController;
use fotella_catalog::{CatalogIndex, SCHEMA_VERSION};
use fotella_ui::gallery::{IndexNotice, LibrarySurface};

fn tempdir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fotella-wi10-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

fn at(secs: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(secs)
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Every file in `dir`, name to bytes.
fn listing(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_file())
        .map(|p| {
            (
                p.file_name().unwrap().to_string_lossy().into_owned(),
                std::fs::read(&p).unwrap(),
            )
        })
        .collect();
    files.sort();
    files
}

fn assert_usable(index: &Path) {
    let idx = CatalogIndex::open(index).expect("a fresh usable index");
    assert_eq!(idx.schema_version().unwrap(), SCHEMA_VERSION);
    assert_eq!(idx.count().unwrap(), 0);
}

/// A valid index, closed, so its -wal is checkpointed away.
fn valid_index(index: &Path) {
    drop(CatalogIndex::open(index).unwrap());
}

#[test]
fn garbage_file_at_index_path_opens_window_and_rebuilds() {
    let dir = tempdir("garbage");
    let index = dir.join("library.sqlite");
    // Deterministic noise, not a SQLite header.
    let mut bytes = Vec::with_capacity(8192);
    let mut x: u32 = 0x1234_5678;
    for _ in 0..8192 {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        bytes.push(x as u8);
    }
    std::fs::write(&index, &bytes).unwrap();

    let startup = open_or_rebuild_index(&index, at(1_700_000_000));
    let IndexStartup::Rebuilt { quarantined, .. } = &startup else {
        panic!("expected Rebuilt, got {startup:?}");
    };
    let kept = with_suffix(&index, ".quarantine-1700000000");
    assert_eq!(quarantined, &vec![kept.clone()]);
    assert_eq!(std::fs::read(&kept).unwrap(), bytes);
    assert_usable(&index);

    let controller =
        LibraryController::open_after_startup(&index, dir.join("import-journal"), &startup);
    assert!(controller.is_open());
    assert_eq!(
        controller.snapshot().index_notice,
        Some(IndexNotice::Rebuilt { kept })
    );
}

#[test]
fn newer_schema_prompts_and_rebuild_keeps_old_file() {
    let dir = tempdir("newer");
    let index = dir.join("library.sqlite");
    valid_index(&index);
    // PRAGMA user_version lives at byte 60 of the header, big-endian.
    let mut bytes = std::fs::read(&index).unwrap();
    bytes[60..64].copy_from_slice(&(SCHEMA_VERSION + 5).to_be_bytes());
    std::fs::write(&index, &bytes).unwrap();
    let before = listing(&dir);

    let startup = open_or_rebuild_index(&index, at(1_700_000_100));
    assert_eq!(
        startup,
        IndexStartup::NewerSchema {
            found: SCHEMA_VERSION + 5,
            supported: SCHEMA_VERSION
        }
    );
    assert_eq!(listing(&dir), before, "the newer file was left untouched");

    let controller =
        LibraryController::open_after_startup(&index, dir.join("import-journal"), &startup);
    assert!(!controller.is_open());
    assert_eq!(controller.index_notice(), Some(IndexNotice::NewerSchema));
    assert_eq!(listing(&dir), before, "parking reads nothing");

    let rebuilt = rebuild_after_newer(&index, at(1_700_000_200));
    let IndexStartup::Rebuilt { quarantined, .. } = &rebuilt else {
        panic!("expected Rebuilt, got {rebuilt:?}");
    };
    let kept = with_suffix(&index, ".quarantine-1700000200");
    assert_eq!(quarantined, &vec![kept.clone()]);
    assert_eq!(std::fs::read(&kept).unwrap(), bytes);
    assert_usable(&index);
}

#[test]
fn newer_schema_rebuild_action_opens_the_library() {
    let dir = tempdir("newer-action");
    let index = dir.join("library.sqlite");
    valid_index(&index);
    let mut bytes = std::fs::read(&index).unwrap();
    bytes[60..64].copy_from_slice(&(SCHEMA_VERSION + 1).to_be_bytes());
    std::fs::write(&index, &bytes).unwrap();
    let startup = open_or_rebuild_index(&index, SystemTime::now());
    let controller =
        LibraryController::open_after_startup(&index, dir.join("import-journal"), &startup);
    controller.rebuild_index().unwrap();
    assert!(controller.is_open());
    assert!(matches!(
        controller.snapshot().index_notice,
        Some(IndexNotice::Rebuilt { .. })
    ));
    assert_usable(&index);
}

#[test]
fn integrity_failure_quarantines_wal_and_shm() {
    let dir = tempdir("integrity");
    let index = dir.join("library.sqlite");
    valid_index(&index);
    let mut bytes = std::fs::read(&index).unwrap();
    let page = u16::from_be_bytes([bytes[16], bytes[17]]) as usize;
    assert!(
        bytes.len() >= page * 3,
        "the index has a second b-tree page"
    );
    // Page 2 is a b-tree page the header and sqlite_master still point at.
    // An invalid page type byte is damage only integrity_check sees.
    bytes[page] = 0x77;
    std::fs::write(&index, &bytes).unwrap();
    let wal = with_suffix(&index, "-wal");
    let shm = with_suffix(&index, "-shm");
    std::fs::write(&wal, b"").unwrap();
    std::fs::write(&shm, b"").unwrap();

    let startup = open_or_rebuild_index(&index, at(1_700_000_300));
    let IndexStartup::Rebuilt {
        quarantined,
        reason,
    } = &startup
    else {
        panic!("expected Rebuilt, got {startup:?}");
    };
    // The damaged page makes the check itself fail with SQLITE_CORRUPT
    // rather than return non-`ok` rows; both count as an integrity failure.
    assert!(reason.starts_with("integrity check failed"), "{reason}");
    let suffix = ".quarantine-1700000300";
    assert_eq!(
        quarantined,
        &vec![
            with_suffix(&index, suffix),
            with_suffix(&wal, suffix),
            with_suffix(&shm, suffix),
        ]
    );
    for q in quarantined {
        assert!(q.is_file(), "{} exists", q.display());
    }
    assert_eq!(std::fs::read(with_suffix(&index, suffix)).unwrap(), bytes);
    assert_usable(&index);
}

#[test]
fn integrity_seam_and_collision_add_a_counter() {
    let dir = tempdir("collision");
    let index = dir.join("library.sqlite");
    valid_index(&index);
    let taken = with_suffix(&index, ".quarantine-1700000400");
    std::fs::write(&taken, b"earlier").unwrap();
    let faults = RecoveryFaults {
        integrity: Some(
            "*** in database main ***\nPage 3: btreeInitPage() returns error code 11".into(),
        ),
        ..RecoveryFaults::default()
    };
    let startup = open_or_rebuild_index_with(&index, at(1_700_000_400), &faults);
    let IndexStartup::Rebuilt { quarantined, .. } = &startup else {
        panic!("expected Rebuilt, got {startup:?}");
    };
    assert_eq!(
        quarantined,
        &vec![with_suffix(&index, ".quarantine-1700000400-1")]
    );
    assert_eq!(std::fs::read(&taken).unwrap(), b"earlier");
    assert_usable(&index);
}

#[test]
fn rebuild_failure_still_opens_a_window() {
    let dir = tempdir("rename-fails");
    let index = dir.join("library.sqlite");
    std::fs::write(&index, b"this is not a sqlite database, it is damaged").unwrap();
    let before = listing(&dir);
    let faults = RecoveryFaults {
        fail_rename: true,
        ..RecoveryFaults::default()
    };
    let startup = open_or_rebuild_index_with(&index, at(1_700_000_500), &faults);
    let IndexStartup::RebuildFailed { reason } = &startup else {
        panic!("expected RebuildFailed, got {startup:?}");
    };
    assert!(reason.contains("could not be moved aside"), "{reason}");
    assert_eq!(listing(&dir), before, "the old file is untouched");

    let controller =
        LibraryController::open_after_startup(&index, dir.join("import-journal"), &startup);
    assert!(!controller.is_open());
    let snapshot = controller.snapshot();
    assert!(snapshot.entries.is_empty());
    assert!(matches!(
        snapshot.index_notice,
        Some(IndexNotice::Failed { .. })
    ));
    controller.start_scan().unwrap();
    assert_eq!(listing(&dir), before, "a parked library writes nothing");
}

#[test]
fn healthy_index_is_left_alone() {
    let dir = tempdir("healthy");
    let index = dir.join("library.sqlite");
    assert_eq!(
        open_or_rebuild_index(&index, SystemTime::now()),
        IndexStartup::Healthy
    );
    assert_eq!(
        open_or_rebuild_index(&index, SystemTime::now()),
        IndexStartup::Healthy
    );
    // Startup on a healthy index adds no -wal or -shm and leaves the bytes.
    let before = listing(&dir);
    assert_eq!(
        open_or_rebuild_index(&index, SystemTime::now()),
        IndexStartup::Healthy
    );
    assert_eq!(
        listing(&dir),
        before,
        "healthy startup changed the directory"
    );
    let controller = LibraryController::open_after_startup(
        &index,
        dir.join("import-journal"),
        &IndexStartup::Healthy,
    );
    assert!(controller.is_open());
    assert_eq!(controller.index_notice(), None);
}

// Step 14 remainder (WI-10 fix 4): the Settings list and remove action.

const DAY_SECS: u64 = 24 * 60 * 60;

fn quarantine_name(index: &Path, secs: u64) -> PathBuf {
    with_suffix(index, &format!(".quarantine-{secs}"))
}

fn settings_controller(dir: &Path, index: &Path) -> LibraryController {
    LibraryController::open_after_startup(index, dir.join("import-journal"), &IndexStartup::Healthy)
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

#[test]
fn settings_lists_quarantined_index_files_older_than_retention() {
    let dir = tempdir("settings-list");
    let index = dir.join("library.sqlite");
    valid_index(&index);
    let old = quarantine_name(&index, now_secs() - 40 * DAY_SECS);
    let young = quarantine_name(&index, now_secs() - 5 * DAY_SECS);
    std::fs::write(&old, b"old").unwrap();
    std::fs::write(&young, b"young").unwrap();
    let controller = settings_controller(&dir, &index);
    let rows = controller.quarantined_index_files();
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].path, old);
    // The date is a YYYY-MM-DD day, 40 days back.
    let date = &rows[0].date;
    assert_eq!(date.len(), 10, "{date}");
    assert!(
        date.as_bytes()[4] == b'-' && date.as_bytes()[7] == b'-',
        "{date}"
    );
    // Listing removes nothing.
    assert!(old.exists() && young.exists());
}

#[test]
fn settings_remove_quarantined_deletes_only_the_chosen_file() {
    let dir = tempdir("settings-remove");
    let index = dir.join("library.sqlite");
    valid_index(&index);
    let first = quarantine_name(&index, now_secs() - 60 * DAY_SECS);
    let second = quarantine_name(&index, now_secs() - 50 * DAY_SECS);
    std::fs::write(&first, b"a").unwrap();
    std::fs::write(&second, b"b").unwrap();
    let controller = settings_controller(&dir, &index);
    controller.remove_quarantined_index_file(&first).unwrap();
    assert!(!first.exists());
    assert!(second.exists());
    assert!(index.exists(), "the live index stays");
    // A path that is not a quarantine sibling is refused with its error.
    let stranger = dir.join("photo.jpg");
    std::fs::write(&stranger, b"x").unwrap();
    let error = controller
        .remove_quarantined_index_file(&stranger)
        .unwrap_err();
    assert!(error.contains("not a quarantined copy"), "{error}");
    assert!(stranger.exists());
    let rows = controller.quarantined_index_files();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].path, second);
}

#[test]
fn settings_quarantine_list_is_empty_without_quarantine_files() {
    let dir = tempdir("settings-empty");
    let index = dir.join("library.sqlite");
    valid_index(&index);
    let controller = settings_controller(&dir, &index);
    assert!(controller.quarantined_index_files().is_empty());
}

#[test]
fn settings_never_offers_the_live_index_file() {
    let dir = tempdir("settings-live");
    let index = dir.join("library.sqlite");
    valid_index(&index);
    std::fs::write(with_suffix(&index, "-wal"), b"wal").unwrap();
    let controller = settings_controller(&dir, &index);
    assert!(controller.quarantined_index_files().is_empty());
    let error = controller
        .remove_quarantined_index_file(&index)
        .unwrap_err();
    assert!(error.contains("not a quarantined copy"), "{error}");
    assert!(index.exists());
}
