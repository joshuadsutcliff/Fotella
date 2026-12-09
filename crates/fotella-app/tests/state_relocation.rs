//! WI-41 part (b): the album book and the roots file move out of the cache
//! directory to the settings directory, once, and stay beside the index under
//! an explicit `--index`.
//!
//! The binary tests spawn the real `fotella` with the startup trace seam on
//! (see `src/instance.rs`), so no test needs a window. Each test gives the
//! child its own fake home, so the real user directories are never touched.
//! The three-host run belongs to the conductor. Only `macos-build-host` runs these.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use fotella_core::{migrate_state_file, Migration, MigrationStep};

static COUNTER: AtomicU64 = AtomicU64::new(0);

const BOOK: &str = "fotella-albums.ini";
const ROOTS: &str = "fotella-library.roots";
const ALBUM_TEXT: &str = "[fotella.album:fa-0123456789abcdef]\ntitle=Lisbon\ndescription=June\n";

fn tempdir(name: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("fotella-wi41b-{name}-{n}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

/// A fake home for one child process, with every platform variable the app
/// reads to place its directories.
struct Home {
    root: PathBuf,
}

impl Home {
    fn new(name: &str) -> Home {
        Home {
            root: tempdir(name),
        }
    }
    /// What `cache_dir()` resolves to for the child.
    fn cache(&self) -> PathBuf {
        self.root.join("cache").join("fotella")
    }
    /// What `fotella_core::default_path().parent()` resolves to for the child.
    fn settings(&self) -> PathBuf {
        if cfg!(target_os = "macos") {
            self.root.join("Library/Application Support/Fotella")
        } else if cfg!(windows) {
            self.root.join("roaming").join("Fotella")
        } else {
            self.root.join("config").join("fotella")
        }
    }
    fn index(&self) -> PathBuf {
        self.cache().join("library.sqlite")
    }
    fn trace(&self) -> PathBuf {
        self.root.join("trace.txt")
    }
    fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_fotella"));
        cmd.env("HOME", &self.root)
            .env("XDG_CACHE_HOME", self.root.join("cache"))
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("LOCALAPPDATA", self.root.join("local"))
            .env("APPDATA", self.root.join("roaming"))
            .env("FOTELLA_STARTUP_TRACE", self.trace())
            .env("FOTELLA_STARTUP_TRACE_STOP", "1")
            .stdin(Stdio::null());
        cmd
    }
    /// A launch with no `--index`: the default scope.
    fn launch(&self, folder: Option<&Path>) -> Output {
        let mut cmd = self.command();
        if let Some(folder) = folder {
            cmd.arg(folder);
        }
        cmd.output().expect("the fotella binary runs")
    }
}

fn text(out: &Output) -> String {
    format!(
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn photo_folder(name: &str) -> PathBuf {
    let dir = tempdir(name);
    // A file the app never opens in a startup-only run. The test checks the
    // bytes are still there afterwards.
    fs::write(dir.join("one.jpg"), b"not really a jpeg, kept as is").unwrap();
    dir
}

/// Add `folder` as a root of the library whose roots file is `roots` and
/// whose index is `index`, through the catalog's own API.
fn add_root(index: &Path, roots: &Path, folder: &Path) {
    let mut idx = fotella_catalog::CatalogIndex::open(index).unwrap();
    let mut library = fotella_catalog::Library::open(roots).unwrap();
    library.add_root(folder, &mut idx).unwrap();
    assert!(roots.is_file());
}

/// Put a library in the old layout: the roots file and the book beside the
/// index in the cache directory.
fn seed_old_layout(home: &Home, folder: &Path) {
    fs::create_dir_all(home.cache()).unwrap();
    add_root(&home.index(), &home.cache().join(ROOTS), folder);
    fs::write(home.cache().join(BOOK), ALBUM_TEXT).unwrap();
    fs::write(home.cache().join(format!("{BOOK}.lock")), b"").unwrap();
    assert!(!home.settings().join(ROOTS).exists());
}

#[test]
fn albums_and_roots_move_once_and_survive_a_cache_clean() {
    let home = Home::new("move-once");
    let photos = photo_folder("move-once-photos");
    seed_old_layout(&home, &photos);
    let roots_before = fs::read(home.cache().join(ROOTS)).unwrap();

    let out = home.launch(None);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    // Both files are in the settings directory with the old bytes.
    assert_eq!(
        fs::read(home.settings().join(BOOK)).unwrap(),
        ALBUM_TEXT.as_bytes()
    );
    assert_eq!(fs::read(home.settings().join(ROOTS)).unwrap(), roots_before);
    // The cache copies are set aside, never deleted.
    assert!(!home.cache().join(BOOK).exists());
    assert!(!home.cache().join(ROOTS).exists());
    assert_eq!(
        fs::read(home.cache().join(format!("{BOOK}.migrated"))).unwrap(),
        ALBUM_TEXT.as_bytes()
    );
    assert_eq!(
        fs::read(home.cache().join(format!("{ROOTS}.migrated"))).unwrap(),
        roots_before
    );
    // The lock file moved with the book as a pair: the old one is gone and
    // the migration made no copy of it.
    assert!(!home.cache().join(format!("{BOOK}.lock")).exists());
    assert!(!home.settings().join(format!("{BOOK}.lock")).exists());

    // A second launch moves nothing more.
    let again = home.launch(None);
    assert_eq!(again.status.code(), Some(0), "{}", text(&again));
    assert_eq!(
        fs::read(home.settings().join(BOOK)).unwrap(),
        ALBUM_TEXT.as_bytes()
    );
    assert_eq!(fs::read(home.settings().join(ROOTS)).unwrap(), roots_before);

    // A cache clean takes the whole cache directory. The state stays.
    fs::remove_dir_all(home.cache()).unwrap();
    let after = home.launch(None);
    assert_eq!(after.status.code(), Some(0), "{}", text(&after));
    assert_eq!(
        fs::read(home.settings().join(BOOK)).unwrap(),
        ALBUM_TEXT.as_bytes()
    );
    assert_eq!(fs::read(home.settings().join(ROOTS)).unwrap(), roots_before);
    assert!(photos.join("one.jpg").is_file());
}

#[test]
fn migration_killed_between_copy_and_rename_converges() {
    let dir = tempdir("killed");
    let old = dir.join("cache").join(BOOK);
    let new = dir.join("settings").join(BOOK);
    fs::create_dir_all(old.parent().unwrap()).unwrap();
    fs::write(&old, ALBUM_TEXT).unwrap();

    // Killed after the copy, before the rename into place.
    let mut kill = |step: MigrationStep| {
        if step == MigrationStep::Copied {
            Err(std::io::Error::other("killed"))
        } else {
            Ok(())
        }
    };
    assert!(migrate_state_file(&old, &new, 100, &mut kill).is_err());
    assert!(old.is_file(), "the original is untouched");
    assert!(!new.exists(), "nothing is published yet");

    // A second run finishes.
    let got = migrate_state_file(&old, &new, 101, &mut |_| Ok(())).unwrap();
    assert_eq!(got, Migration::Moved);
    assert_eq!(fs::read(&new).unwrap(), ALBUM_TEXT.as_bytes());
    assert!(!old.exists());
    assert!(old.with_file_name(format!("{BOOK}.migrated")).is_file());

    // Killed after the rename into place, before the original is set aside.
    let old2 = dir.join("cache2").join(ROOTS);
    let new2 = dir.join("settings").join(ROOTS);
    fs::create_dir_all(old2.parent().unwrap()).unwrap();
    fs::write(&old2, b"roots").unwrap();
    let mut kill_late = |step: MigrationStep| {
        if step == MigrationStep::Published {
            Err(std::io::Error::other("killed"))
        } else {
            Ok(())
        }
    };
    assert!(migrate_state_file(&old2, &new2, 100, &mut kill_late).is_err());
    assert!(old2.is_file() && new2.is_file(), "both exist, equal");
    let got = migrate_state_file(&old2, &new2, 101, &mut |_| Ok(())).unwrap();
    assert_eq!(got, Migration::AlreadyThere);
    assert!(!old2.exists());
    assert_eq!(fs::read(&new2).unwrap(), b"roots");

    // Nothing left to do on a third run.
    let got = migrate_state_file(&old2, &new2, 102, &mut |_| Ok(())).unwrap();
    assert_eq!(got, Migration::NothingToMove);
}

#[test]
fn both_present_and_different_keeps_the_settings_copy_and_the_cache_copy() {
    let home = Home::new("diverged");
    let photos = photo_folder("diverged-photos");
    seed_old_layout(&home, &photos);
    let newer = "[fotella.album:fa-fedcba9876543210]\ntitle=Settings copy\ndescription=x\n";
    fs::create_dir_all(home.settings()).unwrap();
    fs::write(home.settings().join(BOOK), newer).unwrap();

    let out = home.launch(None);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    // The settings copy wins and is untouched.
    assert_eq!(
        fs::read(home.settings().join(BOOK)).unwrap(),
        newer.as_bytes()
    );
    // The cache copy is kept under a new name, and the bytes are the old ones.
    let kept: Vec<PathBuf> = fs::read_dir(home.cache())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(&format!("{BOOK}.cache-copy-"))
        })
        .collect();
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(fs::read(&kept[0]).unwrap(), ALBUM_TEXT.as_bytes());
    assert!(!home.cache().join(BOOK).exists());
    // The roots file had no settings copy, so it simply moved.
    assert!(home.settings().join(ROOTS).is_file());
}

#[test]
fn roots_and_albums_stay_beside_an_explicit_index() {
    let home = Home::new("explicit");
    let photos = photo_folder("explicit-photos");
    let scope = tempdir("explicit-scope");
    let index = scope.join("index.sqlite");
    // Files beside the explicit index must not move.
    fs::write(scope.join(BOOK), ALBUM_TEXT).unwrap();
    add_root(&index, &scope.join(ROOTS), &photos);
    let roots_before = fs::read(scope.join(ROOTS)).unwrap();
    let out = home.command().arg("--index").arg(&index).output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    assert_eq!(fs::read(scope.join(ROOTS)).unwrap(), roots_before);
    assert_eq!(fs::read(scope.join(BOOK)).unwrap(), ALBUM_TEXT.as_bytes());
    assert!(!home.settings().join(ROOTS).exists());
    assert!(!home.settings().join(BOOK).exists());
    let moved: Vec<_> = fs::read_dir(&scope)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".migrated") || n.contains(".cache-copy-"))
        .collect();
    assert!(moved.is_empty(), "{moved:?}");
}

#[test]
fn cache_clean_between_launches_loses_nothing_irrecoverable() {
    let home = Home::new("clean");
    let photos = photo_folder("clean-photos");
    seed_old_layout(&home, &photos);
    let first = home.launch(None);
    assert_eq!(first.status.code(), Some(0), "{}", text(&first));
    let book = fs::read(home.settings().join(BOOK)).unwrap();
    let roots = fs::read(home.settings().join(ROOTS)).unwrap();

    // Stand-ins for both journals and the old lock file, then the clean:
    // the whole cache directory goes, the way a cache cleaner removes it.
    fs::create_dir_all(home.cache().join("import-journal")).unwrap();
    fs::write(home.cache().join("import-journal").join("shoot"), b"j").unwrap();
    fs::write(home.cache().join("output-journal.fojl"), b"FOTOUTJ\x01").unwrap();
    fs::write(home.cache().join(format!("{BOOK}.lock")), b"").unwrap();
    fs::remove_dir_all(home.cache()).unwrap();

    let second = home.launch(None);
    assert_eq!(second.status.code(), Some(0), "{}", text(&second));
    // No photo file is lost, and the book and the roots are the same bytes.
    assert_eq!(
        fs::read(photos.join("one.jpg")).unwrap(),
        b"not really a jpeg, kept as is"
    );
    assert_eq!(fs::read(home.settings().join(BOOK)).unwrap(), book);
    assert_eq!(fs::read(home.settings().join(ROOTS)).unwrap(), roots);
    // The library came back on its own roots: the index was rebuilt in the
    // cache directory and the app reached the end of startup.
    assert!(home.index().is_file());
    let trace = fs::read_to_string(home.trace()).unwrap();
    assert!(trace.lines().any(|l| l == "library-open"), "{trace}");
}
