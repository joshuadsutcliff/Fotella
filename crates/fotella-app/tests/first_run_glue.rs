//! The app side of the first-run setup: adding a ticked folder as a root, the
//! startup gate and the silent default root. Every test reads the state back
//! from disk, in a temp folder. Nothing here touches the real settings.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use fotella_app::library_ui::{launch_folder, LibraryController};
use fotella_core::{recommended_setup_answers, Settings, CURRENT_SETUP_VERSION};
use fotella_ui::gallery::{setup_due, LibrarySurface};

fn tempdir(name: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "fotella-firstrun-{name}-{n}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

fn open(work: &Path) -> LibraryController {
    LibraryController::open(work.join("library.sqlite"), work.join("journal")).unwrap()
}

fn roots(c: &LibraryController) -> Vec<PathBuf> {
    c.snapshot().roots.into_iter().map(|r| r.path).collect()
}

fn roots_file(work: &Path) -> String {
    std::fs::read_to_string(work.join(fotella_catalog::LIBRARY_FILE_NAME)).unwrap_or_default()
}

fn folder(base: &Path, name: &str) -> PathBuf {
    let p = base.join(name);
    std::fs::create_dir_all(&p).unwrap();
    p.canonicalize().unwrap()
}

#[test]
fn done_path_stores_folders_in_settings_and_roots_file() {
    let dir = tempdir("done");
    let work = folder(&dir, "work");
    let a = folder(&dir, "a");
    let b = folder(&dir, "b");
    let settings_path = dir.join("settings.json");
    let mut answers = recommended_setup_answers(&dir);
    answers.watched_folders = vec![a.clone(), b.clone()];
    let mut settings = Settings::default();
    settings.commit_setup(&answers);
    settings.save(&settings_path).unwrap();

    let c = open(&work);
    for f in &answers.watched_folders {
        c.add_watched_folder(f).unwrap();
    }
    drop(c);

    let disk = Settings::try_load(&settings_path).unwrap();
    assert_eq!(disk.setup_version, CURRENT_SETUP_VERSION);
    assert_eq!(disk.watched_folders, vec![a.clone(), b.clone()]);
    let file = roots_file(&work);
    // The roots file stores paths hex-encoded, one `root` line each.
    assert_eq!(
        file.lines().filter(|l| l.starts_with("root ")).count(),
        2,
        "{file}"
    );
    let reopened = roots(&open(&work));
    assert!(
        reopened.contains(&a) && reopened.contains(&b),
        "{reopened:?}"
    );
}

#[test]
fn add_watched_folder_twice_is_success_with_one_root() {
    let dir = tempdir("twice");
    let work = folder(&dir, "work");
    let a = folder(&dir, "a");
    let c = open(&work);
    c.add_watched_folder(&a).unwrap();
    c.add_watched_folder(&a).unwrap();
    assert_eq!(roots(&c), vec![a.clone()]);
    drop(c);
    assert_eq!(roots(&open(&work)), vec![a]);
}

#[test]
fn gate_opens_for_version_zero_only() {
    let dir = tempdir("gate");
    let path = dir.join("settings.json");
    assert!(setup_due(&path), "no file is a new profile");
    let mut s = Settings::default();
    s.save(&path).unwrap();
    assert!(setup_due(&path), "setup_version 0");
    s.setup_version = CURRENT_SETUP_VERSION;
    s.save(&path).unwrap();
    assert!(!setup_due(&path), "setup_version current");
}

fn pictures_default(home: &Path) -> impl FnOnce() -> Result<(PathBuf, bool), String> {
    let p = home.join("Pictures");
    move || Ok((p, true))
}

#[test]
fn pending_setup_with_empty_roots_adds_no_default_root() {
    let dir = tempdir("nodefault");
    let work = folder(&dir, "work");
    let pictures = folder(&dir, "Pictures");
    let c = open(&work);
    let persisted = roots(&c);
    assert!(persisted.is_empty());
    let (root, add) = launch_folder(None, &persisted, true, pictures_default(&dir)).unwrap();
    assert_eq!(root, pictures);
    assert!(!add, "no silent default while setup is pending");
    // Setup done: the old default still applies.
    let (_, add) = launch_folder(None, &persisted, false, pictures_default(&dir)).unwrap();
    assert!(add);
    assert!(roots(&c).is_empty());
    assert_eq!(roots_file(&work), "");
}

#[test]
fn pending_setup_with_existing_roots_still_loads_them() {
    let dir = tempdir("existing");
    let work = folder(&dir, "work");
    let keep = folder(&dir, "keep");
    let c = open(&work);
    c.add_watched_folder(&keep).unwrap();
    drop(c);
    // A new launch of that profile, with setup pending.
    let persisted = roots(&open(&work));
    assert_eq!(persisted, vec![keep.clone()]);
    let (root, add) =
        launch_folder(None, &persisted, true, || panic!("no default needed")).unwrap();
    assert_eq!(root, keep);
    assert!(!add);
}

#[test]
fn failing_add_surfaces_error_and_folders_stay_in_settings() {
    let dir = tempdir("fail");
    let work = folder(&dir, "work");
    let missing = dir.join("not-there");
    let settings_path = dir.join("settings.json");
    let mut answers = recommended_setup_answers(&dir);
    answers.watched_folders = vec![missing.clone()];
    let mut settings = Settings::default();
    settings.commit_setup(&answers);
    settings.save(&settings_path).unwrap();

    let c = open(&work);
    let error = c.add_watched_folder(&missing).unwrap_err();
    assert!(!error.is_empty());
    assert!(roots(&c).is_empty());
    assert_eq!(
        c.snapshot().status,
        error,
        "the library status shows the same error"
    );
    let disk = Settings::try_load(&settings_path).unwrap();
    assert_eq!(
        disk.watched_folders,
        vec![missing],
        "the chosen folder is not lost"
    );
}
