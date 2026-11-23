//! WI-16: guided import through the library controller the window uses.
//!
//! This file holds the part of WI-16 landed so far: Cancel while an import
//! runs (change 4). The engine's cancel itself is pinned by
//! `import_crash_resume.rs`. Here the window's path is tested: the controller
//! shares a cancel flag with the engine it starts, `cancel_import` raises it,
//! and the summary counts what was imported and what was cancelled.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fotella_app::fixtures::write_photo;
use fotella_app::library_ui::LibraryController;
use fotella_catalog::{CatalogIndex, DirectDevice, ImportJournal, ImportState, VolumeSource};
use fotella_ui::gallery::{LibrarySnapshot, LibrarySurface};

/// The test entry points, in a module whose path holds `import`, so that
/// `cargo test -p fotella-app import` selects them.
mod guided_import {
    #[test]
    fn cancel_midway_leaves_catalog_consistent_and_never_erases() {
        super::cancel_midway_leaves_catalog_consistent_and_never_erases();
    }
    #[test]
    fn cancel_with_no_import_running_is_refused() {
        super::cancel_with_no_import_running_is_refused();
    }
}

/// How many photos the card holds. Enough that the cancel lands while the
/// engine still has entries to drive.
const CARD: usize = 200;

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
    library: PathBuf,
    card: PathBuf,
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
            "fotella-wi16-{}-{name}-{nanos}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let library = root.join("library");
        let card = root.join("card").join("DCIM");
        std::fs::create_dir_all(&library).unwrap();
        std::fs::create_dir_all(&card).unwrap();
        let root = root.canonicalize().unwrap();
        let library = library.canonicalize().unwrap();
        let card = card.canonicalize().unwrap();
        for i in 0..CARD {
            write_photo(&card, &format!("IMG_{i:04}.jpg")).unwrap();
        }
        let db = root.join("library.sqlite");
        let ui = LibraryController::open_with_source(
            &db,
            root.join("import-journal"),
            Arc::new(NoVolumes),
        )
        .unwrap();
        ui.add_root_path(&library).unwrap();
        let lib = Lib {
            root,
            library,
            card,
            db,
            ui,
        };
        lib.settled(|s| !s.scanning, "the first scan");
        lib
    }

    /// Poll as the window does until `done` holds and nothing is running.
    fn settled(&self, done: impl Fn(&LibrarySnapshot) -> bool, what: &str) -> LibrarySnapshot {
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            // The window asks for the owed scan on each tick. A refusal while
            // an import runs is the window's to ignore too.
            let _ = LibrarySurface::start_scan(&self.ui);
            let s = self.ui.snapshot();
            if !s.busy && !s.importing && done(&s) {
                return s;
            }
            assert!(
                Instant::now() < deadline,
                "{what}: never settled: {}",
                s.status
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn cleanup(self) {
        self.ui.shutdown();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// The file names in `dir`, sorted.
fn names(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

fn cancel_midway_leaves_catalog_consistent_and_never_erases() {
    let lib = Lib::new("cancel");
    let card_before = names(&lib.card);
    assert_eq!(card_before.len(), CARD);

    // Erase is requested, so the test shows a cancel never runs it.
    LibrarySurface::import_folder(&lib.ui, &lib.card, true).unwrap();
    // Cancel once the engine has cataloged its first photo, so the cancel
    // falls midway. The signal is the engine's own journal entry
    // (`cataloged`), not a catalog row: a row can also come from the folder
    // watcher, which catalogs a destination the moment it is published, while
    // the engine still holds that entry at `published` or `verified`. A cancel
    // then lands with no photo cataloged by the import ("Imported 0"), which
    // is the documented contract (a published destination stays) and not a
    // product fault. The watcher's rows stay covered by the checks below.
    let dest = lib.library.join("Imported Photos");
    let rows_in = |dest: &Path| -> Vec<String> {
        CatalogIndex::open(&lib.db)
            .and_then(|index| index.all_paths())
            .unwrap_or_default()
            .into_iter()
            .filter(|p| Path::new(p).starts_with(dest))
            .collect()
    };
    let journal_dir = lib.root.join("import-journal");
    let first_cataloged = || -> bool {
        let Ok(journal) = ImportJournal::open(&journal_dir) else {
            return false;
        };
        journal.shoots().into_iter().any(|shoot| {
            journal
                .view(shoot)
                .is_ok_and(|view| view.entries.contains(&ImportState::Cataloged))
        })
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    while !first_cataloged() {
        assert!(Instant::now() < deadline, "no photo was ever cataloged");
        std::thread::sleep(Duration::from_millis(1));
    }
    LibrarySurface::cancel_import(&lib.ui).unwrap();
    let s = lib.settled(
        |s| s.status.starts_with("Imported "),
        "the cancelled import",
    );

    // "Imported N, cancelled M", with N + M the whole card, N > 0 and M > 0.
    let counts: Vec<usize> = s
        .status
        .split(|c: char| !c.is_ascii_digit())
        .filter(|t| !t.is_empty())
        .map(|t| t.parse().unwrap())
        .collect();
    assert!(s.status.contains(", cancelled "), "status: {}", s.status);
    let (imported, cancelled) = (counts[0], counts[1]);
    println!("cancel_midway: {}", s.status);
    assert_eq!(imported + cancelled, CARD, "{}", s.status);
    assert!(
        imported > 0,
        "the cancel landed before any photo: {}",
        s.status
    );
    assert!(cancelled > 0, "the cancel landed too late: {}", s.status);

    // Never erased: every source is still on the card.
    assert_eq!(names(&lib.card), card_before);
    assert!(!s.import_cancellable, "the cancel is spent");

    // Erase is not offered for the cancelled shoot, and asking for it
    // anyway removes nothing from the card.
    assert_eq!(s.imports.len(), 1, "{:?}", s.imports);
    let shoot = &s.imports[0];
    assert!(
        !shoot.erase_offered,
        "erase offered after a cancel: {shoot:?}"
    );
    let _ = LibrarySurface::erase_shoot(&lib.ui, &shoot.shoot);
    let after = lib.settled(|_| true, "the refused erase");
    assert_eq!(names(&lib.card), card_before, "erase ran: {}", after.status);
    println!("cancel_midway: erase after cancel: {}", after.status);

    // The destination holds the imported photos, at most the one photo in
    // flight (the engine keeps a published destination when it cancels, and
    // the next scan catalogs it), and the sidecar: no staging file.
    let files = names(&dest);
    let photos: Vec<&String> = files.iter().filter(|n| n.ends_with(".jpg")).collect();
    let other: Vec<&String> = files
        .iter()
        .filter(|n| !n.ends_with(".jpg") && !n.starts_with(".fotella.ini"))
        .collect();
    assert!(
        (imported..=imported + 1).contains(&photos.len()),
        "{imported} imported: {files:?}"
    );
    assert!(other.is_empty(), "left behind: {other:?}");

    // Every cataloged photo has a row with its file, and nothing cancelled
    // has a row beyond that one photo in flight.
    let rows = rows_in(&dest);
    assert!(
        (imported..=imported + 1).contains(&rows.len()),
        "{imported} imported: {rows:?}"
    );
    for p in &rows {
        assert!(Path::new(p).is_file(), "a row without its file: {p}");
    }

    // The cancel is spent: a second one has no import to stop.
    assert!(LibrarySurface::cancel_import(&lib.ui).is_err());
    lib.cleanup();
}

fn cancel_with_no_import_running_is_refused() {
    let lib = Lib::new("idle");
    let err = LibrarySurface::cancel_import(&lib.ui).unwrap_err();
    assert_eq!(err, "No import is running");
    lib.cleanup();
}
