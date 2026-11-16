//! The watched-folder list lives in the library's roots file (the one source
//! of truth) and shows in the settings panel. The panel lists exactly what the
//! snapshot holds and changes it with the Folder Manager's own operations, so
//! these tests read the roots file back from disk after each step.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use fotella_app::library_ui::LibraryController;
use fotella_catalog::{Library, LIBRARY_FILE_NAME};
use fotella_ui::gallery::{watched_folder_paths, LibrarySurface};

fn tempdir(name: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("fotella-watched-{name}-{n}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

fn folder(base: &Path, name: &str) -> PathBuf {
    let p = base.join(name);
    std::fs::create_dir_all(&p).unwrap();
    p.canonicalize().unwrap()
}

fn open(work: &Path) -> LibraryController {
    LibraryController::open(work.join("library.sqlite"), work.join("journal")).unwrap()
}

/// The paths in the roots file on disk, in file order.
fn roots_file_paths(work: &Path) -> Vec<PathBuf> {
    Library::open(work.join(LIBRARY_FILE_NAME))
        .unwrap()
        .roots()
        .iter()
        .map(|r| r.path.clone())
        .collect()
}

#[test]
fn the_list_the_settings_panel_shows_is_the_roots_file() {
    let dir = tempdir("shown");
    let work = folder(&dir, "work");
    let a = folder(&dir, "a");
    let b = folder(&dir, "b");
    let c = open(&work);
    assert!(watched_folder_paths(&c.snapshot()).is_empty());
    c.add_watched_folder(&a).unwrap();
    c.add_watched_folder(&b).unwrap();
    let shown = watched_folder_paths(&c.snapshot());
    assert_eq!(shown, vec![a.clone(), b.clone()]);
    assert_eq!(shown, roots_file_paths(&work), "panel list == roots file");
}

#[test]
fn an_add_and_a_remove_from_the_settings_reach_the_roots_file_and_survive_a_reload() {
    let dir = tempdir("edit");
    let work = folder(&dir, "work");
    let a = folder(&dir, "a");
    let b = folder(&dir, "b");
    let c = open(&work);

    // The panel's Add Folder... button runs the Folder Manager's add.
    c.add_watched_folder(&a).unwrap();
    c.add_watched_folder(&b).unwrap();
    assert_eq!(roots_file_paths(&work), vec![a.clone(), b.clone()]);

    // Its Remove button sends the root id of the row it sits on.
    let id_of_a = c
        .snapshot()
        .roots
        .iter()
        .find(|r| r.path == a)
        .map(|r| r.id.clone())
        .unwrap();
    c.remove_root(&id_of_a).unwrap();
    assert_eq!(roots_file_paths(&work), vec![b.clone()]);
    assert_eq!(watched_folder_paths(&c.snapshot()), vec![b.clone()]);
    drop(c);

    // A new launch reads the same list back, in the file and in the panel.
    let c2 = open(&work);
    assert_eq!(watched_folder_paths(&c2.snapshot()), vec![b.clone()]);
    assert_eq!(roots_file_paths(&work), vec![b]);
}
