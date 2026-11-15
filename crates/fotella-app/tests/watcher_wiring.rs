//! WI-11: the folder watcher in the running app.
//!
//! Each case opens a real `LibraryController` over a temp library, lets its
//! first scan settle, then changes the tree from outside and polls the
//! controller's snapshot as the window does, with a deadline. The watch
//! worker, not a rescan the test asks for, must bring the change in.
//!
//! Host precondition on macOS: the folder that holds this test binary must
//! stay small. When `target/<profile>/deps` holds about 160,000 entries, as a
//! long-lived target folder does after many builds, `fseventsd` registers and
//! serves this process slowly. Each `FSEventStreamStart` then waits 0.2 to 0.6
//! seconds in its registration call, and an outside change can miss the 5
//! second deadline. The same binary passes from a small folder. The cause is
//! the host, not the watcher, so the deadline stays. Each deadline message
//! prints the entry count of that folder (`exe_folder_entries`), so a failure
//! of this kind names itself. Prune the target folder (`cargo clean`) and run
//! again. Found by lane F2 on 2026-11-11.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fotella_app::fixtures::write_photo;
use fotella_app::library_ui::LibraryController;
use fotella_app::metadata::SidecarMetadata;
use fotella_catalog::{CatalogIndex, DirectDevice, VolumeSource, WatchKind};
use fotella_ui::gallery::{LibraryRootStatus, LibrarySnapshot, LibrarySurface};
use fotella_ui::metadata::MetadataStore;

/// The test entry points, in a module named after the file so that
/// `cargo test -p fotella-app watcher_wiring` selects them.
mod watcher_wiring {
    #[test]
    fn watcher_running_app_sees_external_add_rename_delete() {
        super::watcher_running_app_sees_external_add_rename_delete();
    }
    #[test]
    fn overflow_triggers_rescan() {
        super::overflow_triggers_rescan();
    }
    #[test]
    fn unmount_marks_offline_remount_rescans() {
        super::unmount_marks_offline_remount_rescans();
    }
    #[test]
    fn own_writes_do_not_echo() {
        super::own_writes_do_not_echo();
    }
    #[test]
    fn sidecar_and_temp_files_never_reindex() {
        super::sidecar_and_temp_files_never_reindex();
    }
}

/// The watcher's deadline for one outside change (the plan's 5 seconds).
const SEEN_WITHIN: Duration = Duration::from_secs(5);
/// A lost or found root is probed every 2 seconds, so it gets longer.
const ROOT_WITHIN: Duration = Duration::from_secs(15);

/// No removable volumes, so a lost root is looked for only beside its path.
struct NoVolumes;

impl VolumeSource for NoVolumes {
    fn mounted_volumes(&self) -> std::io::Result<Vec<PathBuf>> {
        Ok(Vec::new())
    }

    fn direct_devices(&self) -> std::io::Result<Vec<DirectDevice>> {
        Ok(Vec::new())
    }
}

struct Lib {
    root: PathBuf,
    /// The library folder, `<root>/volume/photos`.
    photos: PathBuf,
    db: PathBuf,
    ui: LibraryController,
}

impl Lib {
    fn new(name: &str) -> Lib {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let root = std::env::temp_dir().join(format!(
            "fotella-wi11-{}-{name}-{nanos}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let photos = root.join("volume").join("photos");
        std::fs::create_dir_all(&photos).unwrap();
        let root = root.canonicalize().unwrap();
        let photos = photos.canonicalize().unwrap();
        write_photo(&photos, "a.jpg").unwrap();
        write_photo(&photos, "b.jpg").unwrap();
        let db = root.join("library.sqlite");
        let journal = root.join("import-journal");
        let ui = LibraryController::open_with_source(&db, &journal, Arc::new(NoVolumes)).unwrap();
        ui.add_root_path(&photos).unwrap();
        let lib = Lib {
            root,
            photos,
            db,
            ui,
        };
        lib.settled_with(|s| shown(s).len() == 2, "the first scan");
        lib.wait_watching();
        lib
    }

    /// Poll as the window does until `done` holds and nothing is running.
    fn settled_with(&self, done: impl Fn(&LibrarySnapshot) -> bool, what: &str) -> LibrarySnapshot {
        self.within(Duration::from_secs(60), |s| !s.busy && done(s), what)
    }

    /// Poll as the window does until `done` holds, or fail after `limit`.
    fn within(
        &self,
        limit: Duration,
        done: impl Fn(&LibrarySnapshot) -> bool,
        what: &str,
    ) -> LibrarySnapshot {
        let deadline = Instant::now() + limit;
        loop {
            LibrarySurface::start_scan(&self.ui).unwrap();
            let snapshot = self.ui.snapshot();
            if done(&snapshot) {
                return snapshot;
            }
            assert!(
                Instant::now() < deadline,
                "{what}: not seen within {limit:?}. Shown {:?}, status {:?}, notices {:?}, \
                 watch {:?}, {}",
                shown(&snapshot),
                snapshot.status,
                snapshot.startup_notices,
                self.ui.watch_stats(),
                exe_folder_entries()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Wait until the root's watch is armed, so a change after this is seen.
    fn wait_watching(&self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while self.ui.watch_stats().watching == 0 {
            assert!(Instant::now() < deadline, "the watch never started");
            self.ui.snapshot();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            self.ui.snapshot().watching,
            "the snapshot says nothing is watched"
        );
        // FSEvents and inotify arm a moment after the call returns.
        std::thread::sleep(Duration::from_millis(500));
    }

    fn root_id(&self) -> String {
        self.ui.snapshot().roots[0].id.clone()
    }

    fn rows(&self) -> Vec<String> {
        CatalogIndex::open(&self.db).unwrap().all_paths().unwrap()
    }

    fn row_id(&self, path: &Path) -> Option<i64> {
        CatalogIndex::open(&self.db).unwrap().id_for(path).unwrap()
    }

    fn cleanup(self) {
        self.ui.shutdown();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// The entry count of the folder that holds this test binary, for a deadline
/// message. See the host precondition at the top of this file.
fn exe_folder_entries() -> String {
    let folder = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    match folder.map(|f| std::fs::read_dir(&f).map(|entries| (f, entries.count()))) {
        Some(Ok((folder, count))) => format!(
            "test binary folder {} holds {count} entries (a deadline miss with a count \
             near 160000 is the host precondition, not the watcher)",
            folder.display()
        ),
        Some(Err(error)) => format!("test binary folder not counted: {error}"),
        None => "test binary folder not found".to_string(),
    }
}

fn shown(snapshot: &LibrarySnapshot) -> Vec<String> {
    let mut names: Vec<String> = snapshot
        .entries
        .iter()
        .filter_map(|e| e.path.file_name().map(|n| n.to_string_lossy().into_owned()))
        .collect();
    names.sort();
    names
}

fn watcher_running_app_sees_external_add_rename_delete() {
    let lib = Lib::new("add-rename-delete");
    let before = lib.ui.watch_stats();

    write_photo(&lib.photos, "c.jpg").unwrap();
    lib.within(
        SEEN_WITHIN,
        |s| shown(s) == ["a.jpg", "b.jpg", "c.jpg"],
        "an add",
    );

    let c = lib.photos.join("c.jpg");
    let d = lib.photos.join("d.jpg");
    let id = lib.row_id(&c).expect("the added photo has a row");
    std::fs::rename(&c, &d).unwrap();
    lib.within(
        SEEN_WITHIN,
        |s| shown(s) == ["a.jpg", "b.jpg", "d.jpg"],
        "a rename",
    );
    // A paired rename keeps the row's id. An unpaired one makes a new row.
    // Both are a correct watcher outcome, so only the photo is asserted.
    let renamed = lib.row_id(&d);
    assert!(renamed.is_some(), "the renamed photo has a row");
    if renamed != Some(id) {
        eprintln!("the backend reported the rename unpaired, so the row was made again");
    }

    std::fs::remove_file(&d).unwrap();
    lib.within(SEEN_WITHIN, |s| shown(s) == ["a.jpg", "b.jpg"], "a delete");
    let after = lib.ui.watch_stats();
    assert!(after.applied > before.applied, "{after:?}");
    lib.cleanup();
}

fn overflow_triggers_rescan() {
    let lib = Lib::new("overflow");
    // A change the watcher never reported, as when the OS drops events: the
    // row of b.jpg goes from the index while the file stays. Only a rescan
    // brings it back.
    let b = lib.photos.join("b.jpg");
    assert_eq!(
        CatalogIndex::open(&lib.db)
            .unwrap()
            .delete_by_path(&b)
            .unwrap(),
        1
    );
    lib.ui.reread();
    lib.settled_with(
        |s| shown(s) == ["a.jpg"],
        "the row removed behind the watcher",
    );
    let rescans = lib.ui.watch_stats().rescans;

    // The OS cannot be made to overflow on demand, so the event is handed to
    // the watch worker as the watcher would deliver it.
    let id = lib.root_id();
    lib.ui.inject_watch_event(&id, WatchKind::Overflow).unwrap();
    let snapshot = lib.within(
        SEEN_WITHIN,
        |s| {
            shown(s) == ["a.jpg", "b.jpg"]
                && s.startup_notices.iter().any(|n| n.contains("rescanned"))
        },
        "the overflow rescan",
    );
    assert!(snapshot
        .startup_notices
        .iter()
        .any(|n| n == "Folder photos was rescanned"));
    assert!(lib.ui.watch_stats().rescans > rescans);
    assert!(lib.row_id(&b).is_some());
    lib.cleanup();
}

fn unmount_marks_offline_remount_rescans() {
    let lib = Lib::new("unmount");
    let rows = lib.rows();
    assert_eq!(rows.len(), 2);
    // The volume goes away: its folder leaves the parent the watcher searches.
    let away = lib.root.join("unmounted");
    std::fs::create_dir_all(&away).unwrap();
    let moved = std::fs::rename(lib.root.join("volume"), away.join("volume"));
    if cfg!(windows) {
        // Windows refuses to rename a folder while a handle is open below it,
        // and the watcher holds one on the root (os error 5). The rename
        // cannot stand in for an unmount there, so the case ends at that
        // refusal. A real removable-volume unmount on Windows is not covered.
        let err = moved.expect_err("Windows renamed a watched folder's parent");
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied, "{err}");
        println!("NOT RUN unmount_marks_offline_remount_rescans on Windows: rename refused");
        lib.cleanup();
        return;
    }
    moved.unwrap();
    let snapshot = lib.within(
        ROOT_WITHIN,
        |s| lib.ui.watch_stats().offline == 1 && s.roots[0].status != LibraryRootStatus::Available,
        "the root going offline",
    );
    assert!(snapshot
        .startup_notices
        .iter()
        .any(|n| n.contains("Folder photos is offline")));
    // Its photos are kept in the index, not pruned.
    assert_eq!(lib.rows(), rows, "the offline root's rows were changed");

    // While it is away a photo is added on the volume, so only a rescan at
    // remount can find it.
    write_photo(&away.join("volume").join("photos"), "while-away.jpg").unwrap();
    std::fs::rename(away.join("volume"), lib.root.join("volume")).unwrap();
    let snapshot = lib.within(
        ROOT_WITHIN,
        |s| {
            lib.ui.watch_stats().offline == 0
                && s.roots[0].status == LibraryRootStatus::Available
                && shown(s).len() == 3
        },
        "the remount rescan",
    );
    assert!(snapshot
        .startup_notices
        .iter()
        .any(|n| n.contains("Folder photos is back and was rescanned")));
    assert!(lib.ui.watch_stats().rescans >= 1);
    lib.cleanup();
}

fn own_writes_do_not_echo() {
    let lib = Lib::new("own-writes");
    let moved = lib.photos.join("moved");
    std::fs::create_dir_all(&moved).unwrap();
    lib.within(SEEN_WITHIN, |s| !s.busy, "the new folder");
    let b = lib.photos.join("b.jpg");
    let id = lib.row_id(&b).unwrap();
    let before = lib.ui.watch_stats();

    // The app's own move, through the store the window uses.
    let store = SidecarMetadata::new(CatalogIndex::open(&lib.db).unwrap(), None);
    let new_b = store.move_photo(&b, &moved).unwrap();
    // And the app's own sidecar publish on a photo that stays.
    store
        .write(
            &lib.photos.join("a.jpg"),
            &fotella_catalog::DurableMetadata {
                caption: Some("written by Fotella".into()),
                ..Default::default()
            },
        )
        .unwrap();
    drop(store);

    // The watcher reports the rename, and drops it as Fotella's own.
    let deadline = Instant::now() + SEEN_WITHIN;
    while lib.ui.watch_stats().echoes == before.echoes {
        assert!(
            Instant::now() < deadline,
            "no echo was recognised: {:?}, {}",
            lib.ui.watch_stats(),
            exe_folder_entries()
        );
        lib.ui.snapshot();
        std::thread::sleep(Duration::from_millis(20));
    }
    // Let any late half of the rename arrive.
    std::thread::sleep(Duration::from_millis(1_000));
    lib.ui.snapshot();
    let after = lib.ui.watch_stats();
    assert_eq!(
        after.applied, before.applied,
        "an own write was applied as an outside change: {after:?}"
    );
    assert_eq!(after.rescans, before.rescans);
    // The row kept its id at the new path, and the old path has none.
    assert_eq!(lib.row_id(&new_b), Some(id));
    assert_eq!(lib.row_id(&b), None);

    // An outside change to the same file is not an echo: its identity moved.
    let mut longer = std::fs::read(&new_b).unwrap();
    longer.extend_from_slice(&[0u8; 64]);
    std::fs::write(&new_b, &longer).unwrap();
    let deadline = Instant::now() + SEEN_WITHIN;
    while lib.ui.watch_stats().applied == after.applied {
        assert!(
            Instant::now() < deadline,
            "the outside change was taken for an echo: {:?}, {}",
            lib.ui.watch_stats(),
            exe_folder_entries()
        );
        lib.ui.snapshot();
        std::thread::sleep(Duration::from_millis(20));
    }
    lib.cleanup();
}

fn sidecar_and_temp_files_never_reindex() {
    let lib = Lib::new("sidecars");
    let before = lib.ui.watch_stats();
    let rows = lib.rows();
    // A sidecar, a sidecar temporary, an output stage and an export folder's
    // output: none is a photo to index.
    std::fs::write(lib.photos.join(".fotella.ini"), b"[fotella.meta:a.jpg]\n").unwrap();
    std::fs::write(lib.photos.join(".fotella.ini.123-4.tmp"), b"x").unwrap();
    std::fs::write(lib.photos.join(".fotella-output-1-1.part"), b"x").unwrap();
    let exports = lib.photos.join("fotella-exports");
    std::fs::create_dir_all(&exports).unwrap();
    // The marker an export writes (fotella_export::EXPORT_MARKER_NAME).
    std::fs::write(exports.join(".fotella-exports"), b"fotella-exports v1\n").unwrap();
    write_photo(&exports, "a-fotella.jpg").unwrap();
    // A real photo last, so the test knows the watcher has caught up.
    write_photo(&lib.photos, "z.jpg").unwrap();
    lib.within(
        SEEN_WITHIN,
        |s| shown(s).contains(&"z.jpg".into()),
        "the photo",
    );
    std::thread::sleep(Duration::from_millis(500));
    lib.within(SEEN_WITHIN, |s| !s.busy, "settle");
    let mut expected = rows.clone();
    expected.push(lib.photos.join("z.jpg").display().to_string());
    expected.sort();
    let mut got = lib.rows();
    got.sort();
    assert_eq!(got, expected, "a sidecar or temporary was indexed");
    assert!(lib.ui.watch_stats().applied > before.applied);
    lib.cleanup();
}
