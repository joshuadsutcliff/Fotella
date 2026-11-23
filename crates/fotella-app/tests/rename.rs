//! WI-22: rename a photo in place.
//!
//! Each case builds a real library (photos, sidecars, an index, the move
//! journal) and renames through `SidecarMetadata::rename_photo`, the call the
//! window's F2 field makes. The name rules are one pure function in
//! `fotella-ui` and its table test is `rename_invalid_names_table` there.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fotella_app::metadata::{IntentHook, MoveHook, MoveStep, SidecarMetadata};
use fotella_app::moves::{journal_path, recover_pending_moves, MoveOutcome};
use fotella_app::sidecar::FOTELLA_SIDECAR;
use fotella_catalog::{CatalogIndex, DurableMetadata, Scanner};
use fotella_ui::metadata::MetadataStore;

/// An empty journal: the shared `Journal` header with the move magic.
const HEADER: &[u8] = b"FOTMOVJ\x01";

/// The edit stack and undo history planted for b.jpg.
const EDIT_BODY: &str = "exposure=1.5\r\nschema_version=2\r\nrender_version=2\r\n";
const UNDO_BODY: &str = "0=exposure:1.5:~\r\n";

/// The test entry points, in a module named after the file so that
/// `cargo test -p fotella-app rename` selects them.
mod rename {
    #[test]
    fn rename_keeps_index_id_stars_caption_album_membership_and_edit_stack() {
        super::rename_keeps_index_id_stars_caption_album_membership_and_edit_stack();
    }
    #[test]
    fn rename_collision_is_refused_and_nothing_changes() {
        super::rename_collision_is_refused_and_nothing_changes();
    }
    #[test]
    fn rename_invalid_names_are_refused_by_the_store() {
        super::rename_invalid_names_are_refused_by_the_store();
    }
    #[test]
    fn case_only_rename_on_case_insensitive_volume() {
        super::case_only_rename_on_case_insensitive_volume();
    }
    #[test]
    fn rename_killed_at_each_step_recovers() {
        super::rename_killed_at_each_step_recovers();
    }
    #[test]
    fn rename_does_not_trigger_watcher_reindex() {
        super::rename_does_not_trigger_watcher_reindex();
    }
    #[test]
    fn rename_on_exfat_volume() {
        super::rename_on_exfat_volume();
    }
}

fn tempdir(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let d = std::env::temp_dir().join(format!(
        "fotella-wi22-{}-{name}-{nanos}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

struct Lib {
    root: PathBuf,
    dir: PathBuf,
    db: PathBuf,
    journal: PathBuf,
    book: PathBuf,
    a: PathBuf,
    b: PathBuf,
}

impl Lib {
    fn new(name: &str) -> Lib {
        Lib::in_folder(tempdir(name), None)
    }

    /// A library whose photos are in `photos` (default `<root>/photos`),
    /// with the index, journal and album book under `root`.
    fn in_folder(root: PathBuf, photos: Option<PathBuf>) -> Lib {
        let dir = photos.unwrap_or_else(|| root.join("photos"));
        std::fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.jpg");
        let b = dir.join("b.jpg");
        std::fs::write(&a, b"photo a bytes").unwrap();
        std::fs::write(&b, b"photo b bytes").unwrap();
        let lib = Lib {
            db: root.join("library.sqlite"),
            journal: journal_path(&root),
            book: root.join("fotella-albums.ini"),
            root,
            dir,
            a,
            b,
        };
        let store = lib.store();
        store.project_all(&[lib.a.clone(), lib.b.clone()]).unwrap();
        for p in [&lib.a, &lib.b] {
            store
                .write(
                    p,
                    &DurableMetadata {
                        caption: Some(format!("caption of {}", file(p))),
                        star: Some(true),
                        ..DurableMetadata::default()
                    },
                )
                .unwrap();
        }
        drop(store);
        // An edit stack and its undo history for b.jpg, as the editor writes
        // them, so the rename must carry them.
        let ini = lib.dir.join(FOTELLA_SIDECAR);
        let mut text = std::fs::read_to_string(&ini).unwrap();
        text.push_str(&format!(
            "[fotella.edit:b.jpg]\r\n{EDIT_BODY}[fotella.undo:b.jpg]\r\n{UNDO_BODY}"
        ));
        std::fs::write(&ini, text).unwrap();
        lib
    }

    /// A store over the index with the journal and album book. Scans the tree.
    fn store(&self) -> SidecarMetadata {
        let mut index = CatalogIndex::open(&self.db).unwrap();
        let scanned = Scanner::with_defaults().scan(&self.dir).unwrap();
        index.upsert_all(&scanned).unwrap();
        SidecarMetadata::new(index, None)
            .with_move_journal(self.journal.clone())
            .with_album_book(self.book.clone())
    }

    /// A store over the index with no scan, as startup recovery sees it.
    fn bare_store(&self) -> SidecarMetadata {
        SidecarMetadata::new(CatalogIndex::open(&self.db).unwrap(), None)
            .with_move_journal(self.journal.clone())
            .with_album_book(self.book.clone())
    }

    fn row_at(&self, p: &Path) -> Option<i64> {
        CatalogIndex::open(&self.db).unwrap().id_for(p).unwrap()
    }

    /// The file names in the photo folder, exactly as the directory lists
    /// them, sorted. The lock file is left out.
    fn names(&self) -> Vec<String> {
        let mut out: Vec<String> = std::fs::read_dir(&self.dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            // macOS writes AppleDouble `._` files on exFAT.
            .filter(|n| !n.ends_with(".lock") && !n.starts_with("._"))
            .collect();
        out.sort();
        out
    }

    fn sidecar_text(&self) -> String {
        std::fs::read_to_string(self.dir.join(FOTELLA_SIDECAR)).unwrap()
    }

    /// Every byte the rename could touch: each file in the folder and the
    /// journal.
    fn snapshot(&self) -> Vec<(String, Vec<u8>)> {
        let mut out: Vec<(String, Vec<u8>)> = self
            .names()
            .into_iter()
            .map(|n| {
                let bytes = std::fs::read(self.dir.join(&n)).unwrap();
                (n, bytes)
            })
            .collect();
        out.push((
            "journal".into(),
            std::fs::read(&self.journal).unwrap_or_default(),
        ));
        out
    }

    fn cleanup(self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn file(p: &Path) -> String {
    p.file_name().unwrap().to_string_lossy().into_owned()
}

/// A hook that fails the `nth` time (1-based) the move reaches `stop`.
fn stop_at_nth(stop: MoveStep, nth: usize) -> Arc<MoveHook> {
    let seen = AtomicUsize::new(0);
    Arc::new(move |s: MoveStep| {
        if s == stop && seen.fetch_add(1, Ordering::SeqCst) + 1 == nth {
            Err("injected crash".into())
        } else {
            Ok(())
        }
    })
}

fn stop_at_intent() -> Arc<IntentHook> {
    Arc::new(|| Err("injected crash".into()))
}

/// The records of `name` carried whole: the stars and caption, the edit
/// stack and the undo history.
fn assert_records_at(lib: &Lib, name: &str, caption_of: &str) {
    let text = lib.sidecar_text();
    assert!(
        text.contains(&format!("[fotella.edit:{name}]\r\n{EDIT_BODY}")),
        "edit stack under {name}: {text}"
    );
    assert!(
        text.contains(&format!("[fotella.undo:{name}]\r\n{UNDO_BODY}")),
        "undo history under {name}: {text}"
    );
    let store = lib.bare_store();
    let meta = store.read(&lib.dir.join(name)).unwrap();
    assert_eq!(meta.star, Some(true), "{name}");
    assert_eq!(
        meta.caption.as_deref(),
        Some(format!("caption of {caption_of}").as_str()),
        "{name}"
    );
}

/// Every journaled rename closed: startup recovery has nothing to do and
/// compacts the journal to its header.
fn assert_journal_closed(lib: &Lib) {
    let report = recover_pending_moves(&lib.db, &lib.journal, false);
    assert!(report.outcomes.is_empty(), "{:?}", report.outcomes);
    assert!(report.notices.is_empty(), "{:?}", report.notices);
    assert_eq!(std::fs::read(&lib.journal).unwrap(), HEADER);
}

fn assert_no_records(lib: &Lib, name: &str) {
    let text = lib.sidecar_text();
    for kind in ["meta", "edit", "undo"] {
        assert!(
            !text.contains(&format!("[fotella.{kind}:{name}]")),
            "{kind} left under {name}: {text}"
        );
    }
}

fn rename_keeps_index_id_stars_caption_album_membership_and_edit_stack() {
    let lib = Lib::new("keeps");
    let store = lib.store();
    let album = store.create_album("Trip", "").unwrap();
    store.add_to_album(&lib.b, &album.token).unwrap();
    let id = lib.row_at(&lib.b).unwrap();

    let c = store.rename_photo(&lib.b, "Beach day").unwrap();
    assert_eq!(c, lib.dir.join("Beach day.jpg"));
    assert!(store.in_album(&c, &album.token).unwrap());
    drop(store);

    assert_eq!(lib.names(), [".fotella.ini", "Beach day.jpg", "a.jpg"]);
    assert_eq!(std::fs::read(&c).unwrap(), b"photo b bytes");
    assert_eq!(lib.row_at(&c), Some(id), "the row keeps its id");
    assert_eq!(lib.row_at(&lib.b), None);
    assert_records_at(&lib, "Beach day.jpg", "b.jpg");
    assert_no_records(&lib, "b.jpg");
    // The album still lists it, read back through a fresh store.
    let store = lib.bare_store();
    assert!(store.in_album(&c, &album.token).unwrap());
    let listed = store.albums().unwrap();
    assert_eq!(
        listed
            .iter()
            .find(|i| i.token == album.token)
            .unwrap()
            .members,
        1
    );
    drop(store);
    // a.jpg is untouched and the journal is closed.
    assert!(lib.row_at(&lib.a).is_some());
    assert_journal_closed(&lib);
    lib.cleanup();
}

fn rename_collision_is_refused_and_nothing_changes() {
    let lib = Lib::new("collision");
    let store = lib.store();
    let before = lib.snapshot();
    let id = lib.row_at(&lib.b);
    // The exact name of another photo, the same name in another case, and a
    // file that is not a photo.
    std::fs::write(lib.dir.join("notes.JPG"), b"keep").unwrap();
    let before_notes = lib.snapshot();
    for base in ["a", "A", "notes", "NOTES"] {
        let err = store.rename_photo(&lib.b, base).unwrap_err();
        assert!(err.contains("already exists"), "{base}: {err}");
        assert_eq!(lib.snapshot(), before_notes, "{base}: nothing changed");
    }
    drop(store);
    assert!(lib.b.is_file());
    assert_eq!(lib.row_at(&lib.b), id);
    std::fs::remove_file(lib.dir.join("notes.JPG")).unwrap();
    assert_eq!(lib.snapshot(), before);
    lib.cleanup();
}

fn rename_invalid_names_are_refused_by_the_store() {
    let lib = Lib::new("invalid");
    let store = lib.store();
    let before = lib.snapshot();
    for base in ["", "x/y", ".hidden", "a:b", "CON", "b"] {
        assert!(store.rename_photo(&lib.b, base).is_err(), "{base:?}");
    }
    assert_eq!(lib.snapshot(), before);
    drop(store);
    lib.cleanup();
}

fn case_only_rename_on_case_insensitive_volume() {
    let lib = Lib::new("case");
    let insensitive = lib.dir.join("B.jpg").exists();
    println!(
        "case_only_rename_on_case_insensitive_volume: volume case-insensitive = {insensitive}"
    );
    let store = lib.store();
    let id = lib.row_at(&lib.b);
    let at = store.rename_photo(&lib.b, "B").unwrap();
    drop(store);
    assert_eq!(at, lib.dir.join("B.jpg"));
    // The directory spells the new case, and no temporary name is left.
    assert_eq!(lib.names(), [".fotella.ini", "B.jpg", "a.jpg"]);
    assert_eq!(std::fs::read(&at).unwrap(), b"photo b bytes");
    assert_eq!(lib.row_at(&at), id, "the row keeps its id");
    assert_records_at(&lib, "B.jpg", "b.jpg");
    assert_no_records(&lib, "b.jpg");
    assert_journal_closed(&lib);
    lib.cleanup();
}

fn rename_killed_at_each_step_recovers() {
    // A plain rename stopped after each step: startup recovery finishes it.
    // `None` is the intent step, before the image moves: nothing happened.
    let stops = [
        None,
        Some(MoveStep::File),
        Some(MoveStep::DestSidecar),
        Some(MoveStep::IndexRow),
    ];
    for stop in stops {
        let lib = Lib::new(&format!("kill-{stop:?}"));
        let id = lib.row_at(&lib.b);
        let store = match stop {
            None => lib.store().with_intent_fault(stop_at_intent()),
            Some(step) => lib.store().with_move_fault(stop_at_nth(step, 1)),
        };
        let err = store.rename_photo(&lib.b, "c").unwrap_err();
        assert!(err.contains("injected crash"), "{stop:?}: {err}");
        drop(store);
        let report = recover_pending_moves(&lib.db, &lib.journal, false);
        assert!(report.notices.is_empty(), "{stop:?}: {:?}", report.notices);
        let c = lib.dir.join("c.jpg");
        let (here, gone, from) = match stop {
            None => {
                assert_eq!(report.outcomes[0].1, MoveOutcome::NotStarted);
                ("b.jpg", "c.jpg", "b.jpg")
            }
            Some(_) => {
                assert_eq!(report.outcomes[0].1, MoveOutcome::Completed, "{stop:?}");
                ("c.jpg", "b.jpg", "b.jpg")
            }
        };
        assert_eq!(lib.names(), {
            let mut v = vec![".fotella.ini".to_string(), "a.jpg".into(), here.into()];
            v.sort();
            v
        });
        assert_eq!(
            std::fs::read(lib.dir.join(here)).unwrap(),
            b"photo b bytes",
            "{stop:?}"
        );
        assert_records_at(&lib, here, from);
        assert_no_records(&lib, gone);
        assert_eq!(lib.row_at(&lib.dir.join(here)), id, "{stop:?}: row id");
        assert!(lib.row_at(&lib.dir.join(gone)).is_none());
        assert!(!c.exists() || here == "c.jpg");
        assert_eq!(std::fs::read(&lib.journal).unwrap(), HEADER, "{stop:?}");
        lib.cleanup();
    }

    // A case-only rename stopped in its second hop: recovery finishes the
    // hop and the photo has its new name.
    let lib = Lib::new("kill-case-hop2");
    let id = lib.row_at(&lib.b);
    let store = lib.store().with_move_fault(stop_at_nth(MoveStep::File, 2));
    let err = store.rename_photo(&lib.b, "B").unwrap_err();
    assert!(
        err.contains("injected crash") && err.contains("kept as"),
        "{err}"
    );
    drop(store);
    let report = recover_pending_moves(&lib.db, &lib.journal, false);
    assert_eq!(report.outcomes.len(), 1, "{:?}", report.outcomes);
    assert_eq!(report.outcomes[0].1, MoveOutcome::Completed);
    assert_eq!(lib.names(), [".fotella.ini", "B.jpg", "a.jpg"]);
    assert_records_at(&lib, "B.jpg", "b.jpg");
    assert_eq!(lib.row_at(&lib.dir.join("B.jpg")), id);
    lib.cleanup();

    // Stopped in its first hop: recovery finishes that hop. The photo is
    // whole under the temporary name, with its records and its row, and the
    // user renames it again.
    let lib = Lib::new("kill-case-hop1");
    let id = lib.row_at(&lib.b);
    let store = lib
        .store()
        .with_move_fault(stop_at_nth(MoveStep::IndexRow, 1));
    store.rename_photo(&lib.b, "B").unwrap_err();
    drop(store);
    let report = recover_pending_moves(&lib.db, &lib.journal, false);
    assert_eq!(report.outcomes[0].1, MoveOutcome::Completed);
    let names = lib.names();
    let temp = names
        .iter()
        .find(|n| n.contains(".fotella-rename-"))
        .unwrap_or_else(|| panic!("no temporary name: {names:?}"))
        .clone();
    assert_eq!(names.len(), 3, "{names:?}");
    assert_records_at(&lib, &temp, "b.jpg");
    assert_eq!(lib.row_at(&lib.dir.join(&temp)), id);
    let store = lib.store();
    let at = store.rename_photo(&lib.dir.join(&temp), "B").unwrap();
    drop(store);
    assert_eq!(at, lib.dir.join("B.jpg"));
    assert_eq!(lib.names(), [".fotella.ini", "B.jpg", "a.jpg"]);
    assert_eq!(lib.row_at(&at), id);
    lib.cleanup();
}

/// The watcher half: an open `LibraryController` watching the library. The
/// rename goes through the store as the window's does, and the watcher must
/// drop it as Fotella's own write, not apply it as a delete and an add.
fn rename_does_not_trigger_watcher_reindex() {
    use fotella_app::fixtures::write_photo;
    use fotella_app::library_ui::LibraryController;
    use fotella_catalog::{DirectDevice, VolumeSource};
    use fotella_ui::gallery::LibrarySurface;

    struct NoVolumes;
    impl VolumeSource for NoVolumes {
        fn mounted_volumes(&self) -> std::io::Result<Vec<PathBuf>> {
            Ok(Vec::new())
        }
        fn direct_devices(&self) -> std::io::Result<Vec<DirectDevice>> {
            Ok(Vec::new())
        }
    }
    const SEEN_WITHIN: Duration = Duration::from_secs(15);

    let root = tempdir("watch");
    let photos = root.join("photos");
    std::fs::create_dir_all(&photos).unwrap();
    write_photo(&photos, "a.jpg").unwrap();
    let b = write_photo(&photos, "b.jpg").unwrap();
    let db = root.join("library.sqlite");
    let ui =
        LibraryController::open_with_source(&db, root.join("import-journal"), Arc::new(NoVolumes))
            .unwrap();
    ui.add_root_path(&photos).unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        LibrarySurface::start_scan(&ui).unwrap();
        let s = ui.snapshot();
        if !s.busy && s.entries.len() == 2 {
            break;
        }
        assert!(Instant::now() < deadline, "the first scan never settled");
        std::thread::sleep(Duration::from_millis(20));
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    while ui.watch_stats().watching == 0 {
        assert!(Instant::now() < deadline, "the watch never started");
        ui.snapshot();
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(500));
    let id = CatalogIndex::open(&db)
        .unwrap()
        .id_for(&b)
        .unwrap()
        .unwrap();
    let before = ui.watch_stats();

    let store = SidecarMetadata::new(CatalogIndex::open(&db).unwrap(), None);
    let renamed = store.rename_photo(&b, "renamed").unwrap();
    drop(store);

    let deadline = Instant::now() + SEEN_WITHIN;
    while ui.watch_stats().echoes == before.echoes {
        assert!(
            Instant::now() < deadline,
            "no echo was recognised: {:?}",
            ui.watch_stats()
        );
        ui.snapshot();
        std::thread::sleep(Duration::from_millis(20));
    }
    // Let any late half of the rename arrive.
    std::thread::sleep(Duration::from_millis(1_000));
    ui.snapshot();
    let after = ui.watch_stats();
    assert_eq!(
        after.applied, before.applied,
        "the rename was applied as an outside change: {after:?}"
    );
    assert_eq!(after.rescans, before.rescans);
    let index = CatalogIndex::open(&db).unwrap();
    assert_eq!(index.id_for(&renamed).unwrap(), Some(id));
    assert_eq!(index.id_for(&b).unwrap(), None);
    drop(index);
    ui.shutdown();
    let _ = std::fs::remove_dir_all(&root);
}

fn rename_on_exfat_volume() {
    // The skip is cfg-split so no `return` ends the body on a non-macOS
    // target, where clippy::needless_return fires under -D warnings.
    #[cfg(not(target_os = "macos"))]
    println!("SKIP rename_on_exfat_volume: needs macOS hdiutil");
    #[cfg(target_os = "macos")]
    exfat::run();
}

#[cfg(target_os = "macos")]
mod exfat {
    use super::*;
    use std::process::Command;

    struct Mounted(PathBuf);
    impl Drop for Mounted {
        fn drop(&mut self) {
            let _ = Command::new("/usr/bin/hdiutil")
                .args(["detach", "-force"])
                .arg(&self.0)
                .output();
        }
    }

    pub(super) fn run() {
        if !Path::new("/usr/bin/hdiutil").exists() {
            println!("SKIP rename_on_exfat_volume: needs macOS hdiutil");
            return;
        }
        let root = tempdir("exfat");
        let image = root.join("vol.dmg");
        let mount = root.join("mnt");
        std::fs::create_dir_all(&mount).unwrap();
        let made = Command::new("/usr/bin/hdiutil")
            .args([
                "create", "-size", "20m", "-fs", "ExFAT", "-volname", "FTRENAME",
            ])
            .arg(&image)
            .output();
        match made {
            Ok(o) if o.status.success() => {}
            other => {
                println!("SKIP rename_on_exfat_volume: hdiutil create failed: {other:?}");
                let _ = std::fs::remove_dir_all(&root);
                return;
            }
        }
        let attached = Command::new("/usr/bin/hdiutil")
            .args(["attach", "-nobrowse", "-mountpoint"])
            .arg(&mount)
            .arg(&image)
            .output();
        match attached {
            Ok(o) if o.status.success() => {}
            other => {
                println!("SKIP rename_on_exfat_volume: hdiutil attach failed: {other:?}");
                let _ = std::fs::remove_dir_all(&root);
                return;
            }
        }
        let guard = Mounted(mount.clone());
        let lib = Lib::in_folder(root.clone(), Some(mount.join("photos")));
        let store = lib.store();
        let id = lib.row_at(&lib.b);
        // A plain rename, then a case-only one (exFAT is case-insensitive).
        let c = store.rename_photo(&lib.b, "c").unwrap();
        let big_c = store.rename_photo(&c, "C").unwrap();
        // A collision is refused.
        assert!(store
            .rename_photo(&big_c, "a")
            .unwrap_err()
            .contains("already exists"));
        drop(store);
        assert_eq!(lib.names(), [".fotella.ini", "C.jpg", "a.jpg"]);
        assert_eq!(std::fs::read(&big_c).unwrap(), b"photo b bytes");
        assert_eq!(lib.row_at(&big_c), id);
        assert_records_at(&lib, "C.jpg", "b.jpg");
        assert_no_records(&lib, "b.jpg");
        assert_no_records(&lib, "c.jpg");
        println!(
            "rename_on_exfat_volume: ran on an exFAT image at {}",
            mount.display()
        );
        drop(guard);
        let _ = std::fs::remove_dir_all(&root);
    }
}
