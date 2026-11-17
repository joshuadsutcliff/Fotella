//! The bounded scan, cancellation and the persisted library (contract section
//! 17): real temporary directories, small real JPEG-magic files.

use std::path::{Path, PathBuf};
use std::sync::mpsc;

use fotella_catalog::{
    AddOutcome, CancelToken, CatalogError, CatalogIndex, Library, LibraryError, LibraryRoot,
    RootId, RootScanReport, RootScanResult, RootStatus, ScanOptions, ScanPhase, ScanStop,
    ScannedPhoto, Scanner, LIBRARY_FILE_NAME, LIBRARY_SCAN_MAX_ENTRIES, ROOT_MARKER_NAME,
    SCAN_BATCH_PHOTOS, SCAN_PROGRESS_ENTRIES,
};

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn tempdir() -> TempDir {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "fotella-library-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&path).unwrap();
    TempDir(std::fs::canonicalize(&path).unwrap())
}

const JPEG: &[u8] = b"\xff\xd8\xff\xe0\0\x10JFIF\0 padding padding padding";

fn put(path: &Path) {
    put_bytes(path, JPEG);
}

fn put_bytes(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn s(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// A made-up absolute path in the platform's native form, which is the form every
/// stored path takes (see `rebased` in `index.rs`). `/` is not that form on Windows.
fn native(path: &str) -> PathBuf {
    path.replace('/', std::path::MAIN_SEPARATOR_STR).into()
}

/// A library file and an index in their own directory, and a root directory.
struct Fx {
    base: TempDir,
    lib: Library,
    index: CatalogIndex,
}

impl Fx {
    fn new() -> Fx {
        let base = tempdir();
        let db = base.0.join("db").join("catalog.db");
        std::fs::create_dir_all(db.parent().unwrap()).unwrap();
        let lib = Library::beside(&db).unwrap();
        let index = CatalogIndex::open(&db).unwrap();
        Fx { base, lib, index }
    }

    fn db(&self) -> PathBuf {
        self.base.0.join("db").join("catalog.db")
    }

    fn file(&self) -> PathBuf {
        self.base.0.join("db").join(LIBRARY_FILE_NAME)
    }

    fn dir(&self, name: &str) -> PathBuf {
        let p = self.base.0.join(name);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    fn add(&mut self, name: &str) -> LibraryRoot {
        let dir = self.dir(name);
        match self.lib.add_root(&dir, &mut self.index).unwrap() {
            AddOutcome::Added(root) => root,
            other => panic!("expected Added, got {other:?}"),
        }
    }

    fn scan(&mut self) -> Vec<RootScanReport> {
        self.scan_with(ScanOptions::library_default(), |_| {})
    }

    fn scan_with(
        &mut self,
        options: ScanOptions,
        progress: impl FnMut(fotella_catalog::ScanProgress),
    ) -> Vec<RootScanReport> {
        self.lib
            .scan_blocking(&mut self.index, options, progress)
            .unwrap()
            .roots
    }

    fn reopen(&self) -> Library {
        Library::beside(self.db()).unwrap()
    }
}

fn walked_tree(n: usize) -> TempDir {
    let t = tempdir();
    for i in 0..n {
        put(&t.0.join(format!("{i}.jpg")));
    }
    t
}

fn bounded(n: u64) -> ScanOptions {
    ScanOptions {
        max_entries: Some(n),
        ..ScanOptions::default()
    }
}

fn cancel_options() -> (ScanOptions, CancelToken) {
    let token = CancelToken::new();
    (
        ScanOptions {
            cancel: Some(token.clone()),
            ..ScanOptions::library_default()
        },
        token,
    )
}

/// Sets a directory's mode and restores it on drop, so a failing test still lets
/// its temporary directory be removed. Declare it after the directory's owner.
#[cfg(unix)]
struct Mode(PathBuf);

#[cfg(unix)]
impl Mode {
    fn set(path: &Path, mode: u32) -> Mode {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        Mode(path.to_path_buf())
    }
}

#[cfg(unix)]
impl Drop for Mode {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
    }
}

/// Whether listing `dir` is refused. Root can list anything, and a test whose
/// premise does not hold proves nothing there.
#[cfg(unix)]
fn listing_is_refused(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_err()
}

fn scanned(result: &RootScanResult) -> (&fotella_catalog::ScanEnd, usize, &Vec<String>) {
    match result {
        RootScanResult::Scanned {
            end,
            relinked,
            pruned,
        } => (end, *relinked, pruned),
        other => panic!("expected Scanned, got {other:?}"),
    }
}

// The bound (17.1) and cancellation (17.2).

#[test]
fn defaults_are_off_and_the_library_default_is_bounded() {
    let d = ScanOptions::default();
    assert!(d.cancel.is_none() && d.max_entries.is_none());
    assert_eq!(
        ScanOptions::library_default().max_entries,
        Some(LIBRARY_SCAN_MAX_ENTRIES)
    );
    assert_eq!(LIBRARY_SCAN_MAX_ENTRIES, 10_000_000);
}

#[test]
fn a_tree_of_exactly_n_entries_is_truncated_at_n() {
    let t = walked_tree(3);
    let end = Scanner::new(bounded(3))
        .scan_each(&t.0, |_| Ok(()))
        .unwrap();
    assert_eq!(end.stop, ScanStop::Truncated);
    assert_eq!(end.walked, 3);
    assert_eq!(end.photos, 3);
}

#[test]
fn a_bound_below_the_tree_stops_there_and_above_it_completes() {
    let t = walked_tree(5);
    let mut seen = 0;
    let end = Scanner::new(bounded(2))
        .scan_each(&t.0, |_| {
            seen += 1;
            Ok(())
        })
        .unwrap();
    assert_eq!((end.stop, end.walked, seen), (ScanStop::Truncated, 2, 2));
    let end = Scanner::new(bounded(6))
        .scan_each(&t.0, |_| Ok(()))
        .unwrap();
    assert_eq!((end.stop, end.walked), (ScanStop::Complete, 5));
}

#[test]
fn scan_refuses_a_partial_list() {
    let t = walked_tree(3);
    match Scanner::new(bounded(2)).scan(&t.0) {
        Err(CatalogError::ScanStopped { stop, walked }) => {
            assert_eq!((stop, walked), (ScanStop::Truncated, 2));
        }
        other => panic!("expected ScanStopped, got {other:?}"),
    }
    let (options, token) = cancel_options();
    token.cancel();
    assert!(matches!(
        Scanner::new(options).scan(&t.0),
        Err(CatalogError::ScanStopped {
            stop: ScanStop::Cancelled,
            walked: 0
        })
    ));
}

#[test]
fn cancel_wins_over_truncation_at_the_same_entry() {
    let t = walked_tree(3);
    let (mut options, token) = cancel_options();
    options.max_entries = Some(1);
    let end = Scanner::new(options)
        .scan_each(&t.0, |_| {
            token.cancel();
            Ok(())
        })
        .unwrap();
    assert_eq!((end.stop, end.walked), (ScanStop::Cancelled, 1));
}

#[test]
fn a_nested_marker_directory_is_skipped_reported_and_not_counted() {
    let t = tempdir();
    put(&t.0.join("top.jpg"));
    put(&t.0.join("inner/hidden.jpg"));
    std::fs::write(t.0.join("inner").join(ROOT_MARKER_NAME), b"any contents").unwrap();
    // A marker at the walk's own start does not stop the walk.
    std::fs::write(t.0.join(ROOT_MARKER_NAME), b"any contents").unwrap();
    let mut names = Vec::new();
    let end = Scanner::with_defaults()
        .scan_each(&t.0, |p| {
            names.push(p.path);
            Ok(())
        })
        .unwrap();
    assert_eq!(names, vec![t.0.join("top.jpg")]);
    assert_eq!(end.nested_roots, vec![t.0.join("inner")]);
    assert_eq!(end.walked, 2, "top.jpg and the root's own marker");
}

// What a stopped pass leaves (17.3).

#[test]
fn a_token_set_before_the_pass_touches_nothing_and_stops_later_roots() {
    let mut f = Fx::new();
    let a = f.add("a");
    f.add("b");
    put(&a.path.join("x.jpg"));
    let (options, token) = cancel_options();
    token.cancel();
    let roots = f.scan_with(options, |_| {});
    assert_eq!(scanned(&roots[0].result).0.stop, ScanStop::Cancelled);
    assert_eq!(scanned(&roots[0].result).0.walked, 0);
    assert_eq!(roots[1].result, RootScanResult::NotStarted);
    assert_eq!(f.index.count().unwrap(), 0);
}

#[test]
fn a_cancel_keeps_whole_batches_and_discards_the_batch_in_hand() {
    let mut f = Fx::new();
    let a = f.add("a");
    for i in 0..SCAN_BATCH_PHOTOS + 20 {
        put_bytes(&a.path.join(format!("{i}.jpg")), JPEG);
    }
    let (options, token) = cancel_options();
    let mut reports = Vec::new();
    let roots = f.scan_with(options, |p| {
        reports.push(p);
        token.cancel();
    });
    assert_eq!(scanned(&roots[0].result).0.stop, ScanStop::Cancelled);
    assert_eq!(reports[0].committed, SCAN_BATCH_PHOTOS as u64);
    assert_eq!(f.index.count().unwrap(), SCAN_BATCH_PHOTOS as u64);

    // One complete pass owes the rest, and a further one changes no row.
    let roots = f.scan();
    assert_eq!(scanned(&roots[0].result).0.stop, ScanStop::Complete);
    assert_eq!(f.index.count().unwrap(), SCAN_BATCH_PHOTOS as u64 + 20);
    let first = a.path.join("0.jpg");
    let id = f.index.id_for(&first).unwrap();
    f.scan();
    assert_eq!(f.index.id_for(&first).unwrap(), id);
}

#[test]
fn a_cancel_with_photos_in_hand_commits_none_of_them() {
    let mut f = Fx::new();
    let a = f.add("a");
    // Progress first fires at walked 1024 of 1101 entries (the marker included),
    // so at most 77 entries remain and at least 23 photos are in hand, whatever
    // the walk order. No batch reaches SCAN_BATCH_PHOTOS.
    for i in 0..100 {
        put(&a.path.join(format!("{i}.jpg")));
    }
    for i in 0..1000 {
        std::fs::write(a.path.join(format!("{i}.txt")), b"notes").unwrap();
    }
    let (options, token) = cancel_options();
    let mut in_hand = 0;
    let roots = f.scan_with(options, |p| {
        in_hand = p.photos - p.committed;
        token.cancel();
    });
    assert_eq!(scanned(&roots[0].result).0.stop, ScanStop::Cancelled);
    assert!(in_hand >= 23, "in hand: {in_hand}");
    assert_eq!(f.index.count().unwrap(), 0);
}

#[test]
fn a_file_as_the_start_of_a_scan_is_still_found_and_not_counted() {
    let t = walked_tree(1);
    let file = t.0.join("0.jpg");
    assert_eq!(Scanner::with_defaults().scan(&file).unwrap().len(), 1);
    let end = Scanner::with_defaults()
        .scan_each(&file, |_| Ok(()))
        .unwrap();
    assert_eq!((end.walked, end.photos), (0, 1));
}

#[test]
fn a_truncated_pass_commits_the_batch_in_hand_and_does_no_reconcile() {
    let mut f = Fx::new();
    let a = f.add("a");
    put(&a.path.join("gone.jpg"));
    f.scan();
    std::fs::remove_file(a.path.join("gone.jpg")).unwrap();
    put(&a.path.join("x.jpg"));
    put(&a.path.join("y.jpg"));
    let options = ScanOptions {
        max_entries: Some(2),
        ..ScanOptions::default()
    };
    let roots = f.scan_with(options, |_| {});
    let (end, relinked, pruned) = scanned(&roots[0].result);
    assert_eq!(end.stop, ScanStop::Truncated);
    assert_eq!((relinked, pruned.len()), (0, 0));
    assert!(f.index.id_for(a.path.join("gone.jpg")).unwrap().is_some());
}

#[test]
fn a_cancel_in_the_reconcile_does_no_prune_and_no_relink() {
    let mut f = Fx::new();
    let a = f.add("a");
    let old = a.path.join("one/x.jpg");
    let dead = a.path.join("dead.jpg");
    put(&old);
    put_bytes(&dead, b"\xff\xd8\xff other length");
    f.scan();
    f.index.hash_pending(100).unwrap();
    std::fs::create_dir_all(a.path.join("two")).unwrap();
    std::fs::rename(&old, a.path.join("two/x.jpg")).unwrap();
    std::fs::remove_file(&dead).unwrap();
    let (options, token) = cancel_options();
    let roots = f.scan_with(options, |p| {
        if p.phase == ScanPhase::Reconciling {
            token.cancel();
        }
    });
    let (end, relinked, pruned) = scanned(&roots[0].result);
    assert_eq!(end.stop, ScanStop::Cancelled);
    assert_eq!((relinked, pruned.len()), (0, 0));
    assert!(f.index.id_for(&old).unwrap().is_some());
    assert!(f.index.id_for(&dead).unwrap().is_some());
    assert!(f.index.id_for(a.path.join("two/x.jpg")).unwrap().is_none());
}

// The end of a complete pass (17.4).

#[test]
fn a_complete_pass_prunes_only_under_its_own_root_on_components() {
    let mut f = Fx::new();
    let a = f.add("root");
    let gone = a.path.join("gone.jpg");
    put(&gone);
    f.scan();
    std::fs::remove_file(&gone).unwrap();
    let sibling = f.dir("rootb").join("s.jpg");
    f.index
        .upsert(&ScannedPhoto {
            path: sibling.clone(),
            size: 1,
            modified: None,
            extension: "jpg".into(),
        })
        .unwrap();
    let roots = f.scan();
    assert_eq!(scanned(&roots[0].result).2, &vec![s(&gone)]);
    assert!(f.index.id_for(&sibling).unwrap().is_some());
}

#[test]
fn a_prune_keeps_a_file_that_appears_after_the_walk() {
    let mut f = Fx::new();
    let a = f.add("a");
    let file = a.path.join("x.jpg");
    put(&file);
    f.scan();
    std::fs::remove_file(&file).unwrap();
    let mut reconciles = 0;
    let roots = f.scan_with(ScanOptions::library_default(), |p| {
        if p.phase == ScanPhase::Reconciling {
            reconciles += 1;
            if reconciles == 2 {
                put(&file);
            }
        }
    });
    assert_eq!(reconciles, 2);
    assert!(scanned(&roots[0].result).2.is_empty());
    assert!(f.index.id_for(&file).unwrap().is_some());
}

#[test]
fn a_marker_removed_during_the_pass_refuses_the_prune() {
    for moment in [1, 2] {
        let mut f = Fx::new();
        let a = f.add("a");
        let file = a.path.join("x.jpg");
        put(&file);
        f.scan();
        std::fs::remove_file(&file).unwrap();
        let mut reconciles = 0;
        let roots = f.scan_with(ScanOptions::library_default(), |p| {
            if p.phase == ScanPhase::Reconciling {
                reconciles += 1;
                if reconciles == moment {
                    std::fs::remove_file(a.path.join(ROOT_MARKER_NAME)).unwrap();
                }
            }
        });
        match &roots[0].result {
            RootScanResult::Failed(text) => assert!(text.contains("unavailable"), "{text}"),
            other => panic!("expected Failed, got {other:?}"),
        }
        assert!(f.index.id_for(&file).unwrap().is_some());
    }
}

#[test]
fn a_rename_inside_a_root_keeps_the_id() {
    let mut f = Fx::new();
    let a = f.add("a");
    let old = a.path.join("one/x.jpg");
    let new = a.path.join("two/x.jpg");
    put(&old);
    f.scan();
    f.index.hash_pending(10).unwrap();
    let id = f.index.id_for(&old).unwrap();
    std::fs::create_dir_all(new.parent().unwrap()).unwrap();
    std::fs::rename(&old, &new).unwrap();
    let roots = f.scan();
    let (_, relinked, pruned) = scanned(&roots[0].result);
    assert_eq!((relinked, pruned.len()), (1, 0));
    assert_eq!(f.index.id_for(&new).unwrap(), id);
    assert!(f.index.id_for(&old).unwrap().is_none());
}

#[test]
fn two_new_twins_in_one_root_both_get_rows() {
    let mut f = Fx::new();
    let a = f.add("a");
    put(&a.path.join("one/x.jpg"));
    put(&a.path.join("two/x.jpg"));
    let roots = f.scan();
    assert_eq!(scanned(&roots[0].result).0.photos, 2);
    assert_eq!(f.index.count().unwrap(), 2);
}

#[test]
fn a_new_path_does_not_take_a_row_from_an_offline_root() {
    let mut f = Fx::new();
    let a = f.add("a");
    let b = f.add("b");
    let in_a = a.path.join("x.jpg");
    put(&in_a);
    f.scan();
    f.index.hash_pending(10).unwrap();
    let id = f.index.id_for(&in_a).unwrap();
    std::fs::rename(&a.path, f.base.0.join("a-unmounted")).unwrap();
    let in_b = b.path.join("x.jpg");
    put(&in_b);
    let roots = f.scan();
    assert_eq!(
        roots[0].result,
        RootScanResult::Unavailable(RootStatus::Absent)
    );
    assert_eq!(f.index.id_for(&in_a).unwrap(), id);
    assert_ne!(f.index.id_for(&in_b).unwrap(), id);
    assert!(f.index.id_for(&in_b).unwrap().is_some());
}

#[test]
fn a_library_scan_reports_a_nested_marker_directory() {
    let mut f = Fx::new();
    let a = f.add("a");
    put(&a.path.join("inner/x.jpg"));
    std::fs::write(a.path.join("inner").join(ROOT_MARKER_NAME), b"x").unwrap();
    let roots = f.scan();
    assert_eq!(
        scanned(&roots[0].result).0.nested_roots,
        vec![a.path.join("inner")]
    );
    assert_eq!(f.index.count().unwrap(), 0);
}

#[test]
fn rebase_matches_on_components_and_rolls_back_on_a_collision() {
    let mut index = CatalogIndex::open_in_memory().unwrap();
    let row = |p: &str| ScannedPhoto {
        path: native(p),
        size: 1,
        modified: None,
        extension: "jpg".into(),
    };
    for p in ["/a/b/x.jpg", "/a/b/sub/y.jpg", "/a/bc/x.jpg", "/z/y.jpg"] {
        index.upsert(&row(p)).unwrap();
    }
    let id = index.id_for(native("/a/b/x.jpg")).unwrap();
    assert_eq!(
        index.rebase_root(&native("/a/b"), &native("/n")).unwrap(),
        2
    );
    assert_eq!(index.id_for(native("/n/x.jpg")).unwrap(), id);
    assert!(index.id_for(native("/a/bc/x.jpg")).unwrap().is_some());

    index.upsert(&row("/m/sub/y.jpg")).unwrap();
    let before = index.all_paths().unwrap();
    assert!(matches!(
        index.rebase_root(&native("/n"), &native("/m")),
        Err(CatalogError::PathAlreadyIndexed { .. })
    ));
    assert_eq!(index.all_paths().unwrap(), before);

    // A chain inside one tree does not trip the UNIQUE constraint.
    index.upsert(&row("/n/n/x.jpg")).unwrap();
    assert_eq!(
        index.rebase_root(&native("/n"), &native("/n/n")).unwrap(),
        3
    );
    assert_eq!(
        index
            .delete_under_root(&native("/n"))
            .unwrap()
            .into_iter()
            .filter(|p| Path::new(p).starts_with(native("/n/n")))
            .count(),
        3
    );
    assert!(index.id_for(native("/a/bc/x.jpg")).unwrap().is_some());
}

// The persisted set (17.6).

#[test]
fn the_file_round_trips_in_add_order_and_open_never_writes() {
    let mut f = Fx::new();
    assert!(!f.file().exists(), "an absent file stays absent");
    assert!(f.reopen().roots().is_empty());
    assert!(!f.file().exists());
    let a = f.add("a");
    let b = f.add("b");
    assert_eq!(f.reopen().roots(), &[a, b]);
    let text = std::fs::read_to_string(f.file()).unwrap();
    assert!(text.starts_with("fotella-library v1\nroot fr-"));
    assert!(text.lines().last().unwrap().starts_with("check "));
}

#[test]
fn a_damaged_byte_is_corrupt_with_no_mutation() {
    let mut f = Fx::new();
    f.add("a");
    let good = std::fs::read(f.file()).unwrap();
    for at in [5, 25, good.len() - 3] {
        let mut bad = good.clone();
        bad[at] ^= 0x01;
        std::fs::write(f.file(), &bad).unwrap();
        assert!(
            matches!(
                Library::open(f.file()),
                Err(LibraryError::Corrupt { .. }) | Err(LibraryError::VersionTooNew { .. })
            ),
            "byte {at}"
        );
        assert_eq!(std::fs::read(f.file()).unwrap(), bad);
    }
    std::fs::write(f.file(), b"").unwrap();
    assert!(matches!(
        Library::open(f.file()),
        Err(LibraryError::Corrupt { .. })
    ));
}

#[test]
fn a_newer_version_is_refused_untouched() {
    let f = Fx::new();
    std::fs::write(f.file(), b"fotella-library v2\nwhatever\n").unwrap();
    assert!(matches!(
        Library::open(f.file()),
        Err(LibraryError::VersionTooNew {
            found: 2,
            supported: 1
        })
    ));
    assert_eq!(
        std::fs::read(f.file()).unwrap(),
        b"fotella-library v2\nwhatever\n"
    );
}

// Adding, moving and removing (17.7).

#[test]
fn add_writes_a_marker_and_refuses_what_is_not_a_directory() {
    let mut f = Fx::new();
    let a = f.add("a");
    let marker = std::fs::read_to_string(a.path.join(ROOT_MARKER_NAME)).unwrap();
    assert_eq!(RootId::from_marker_contents(&marker), Some(a.id.clone()));

    let file = f.base.0.join("plain.txt");
    std::fs::write(&file, b"x").unwrap();
    for bad in [file, f.base.0.join("missing")] {
        assert!(matches!(
            f.lib.add_root(&bad, &mut f.index),
            Err(LibraryError::NotADirectory)
        ));
    }
}

#[cfg(unix)]
#[test]
fn a_duplicate_by_symlink_is_already_present_and_writes_nothing() {
    let mut f = Fx::new();
    let a = f.add("a");
    let before = std::fs::read(f.file()).unwrap();
    let link = f.base.0.join("link");
    std::os::unix::fs::symlink(&a.path, &link).unwrap();
    for path in [link, a.path.clone()] {
        assert_eq!(
            f.lib.add_root(&path, &mut f.index).unwrap(),
            AddOutcome::AlreadyPresent(a.clone())
        );
    }
    assert_eq!(std::fs::read(f.file()).unwrap(), before);
}

#[test]
fn a_nested_add_is_refused_both_ways_before_any_marker() {
    let mut f = Fx::new();
    let outer = f.add("outer");
    let inner = outer.path.join("inner");
    std::fs::create_dir_all(&inner).unwrap();
    match f.lib.add_root(&inner, &mut f.index) {
        Err(LibraryError::NestedRoot { inner: i, outer: o }) => {
            assert_eq!((i, o), (inner.clone(), outer.path.clone()));
        }
        other => panic!("{other:?}"),
    }
    assert!(!inner.join(ROOT_MARKER_NAME).exists());

    let child = f.add("top-child-parent/child");
    let parent = f.base.0.join("top-child-parent");
    match f.lib.add_root(&parent, &mut f.index) {
        Err(LibraryError::NestedRoot { inner: i, outer: o }) => {
            assert_eq!((i, o), (child.path.clone(), parent.clone()));
        }
        other => panic!("{other:?}"),
    }
    assert!(!parent.join(ROOT_MARKER_NAME).exists());
}

#[test]
fn a_malformed_marker_is_refused_and_never_overwritten() {
    let mut f = Fx::new();
    let dir = f.dir("a");
    std::fs::write(dir.join(ROOT_MARKER_NAME), b"nonsense").unwrap();
    assert!(matches!(
        f.lib.add_root(&dir, &mut f.index),
        Err(LibraryError::MarkerMalformed)
    ));
    assert_eq!(
        std::fs::read(dir.join(ROOT_MARKER_NAME)).unwrap(),
        b"nonsense"
    );
    assert!(!f.file().exists());
}

#[test]
fn a_moved_root_is_relocated_keeping_ids_and_hashes() {
    let mut f = Fx::new();
    let a = f.add("a");
    let file = a.path.join("sub/x.jpg");
    put(&file);
    f.scan();
    f.index.hash_pending(10).unwrap();
    let before = f.index.photo(&file).unwrap().unwrap();
    let new_dir = f.base.0.join("moved");
    std::fs::rename(&a.path, &new_dir).unwrap();
    match f.lib.add_root(&new_dir, &mut f.index).unwrap() {
        AddOutcome::Relocated { root, from } => {
            assert_eq!((root.id, from), (a.id.clone(), a.path.clone()));
        }
        other => panic!("{other:?}"),
    }
    let after = f.index.photo(new_dir.join("sub/x.jpg")).unwrap().unwrap();
    assert_eq!(
        (after.id, &after.content_hash),
        (before.id, &before.content_hash)
    );
    assert_eq!(f.reopen().roots()[0].path, new_dir);
    assert_eq!(f.lib.status(&f.lib.roots()[0]), RootStatus::Available);
}

#[test]
fn a_relocation_collision_rolls_back_and_keeps_the_file() {
    let mut f = Fx::new();
    let a = f.add("a");
    put(&a.path.join("x.jpg"));
    f.scan();
    let new_dir = f.base.0.join("moved");
    f.index
        .upsert(&ScannedPhoto {
            path: new_dir.join("x.jpg"),
            size: 1,
            modified: None,
            extension: "jpg".into(),
        })
        .unwrap();
    std::fs::rename(&a.path, &new_dir).unwrap();
    let file_before = std::fs::read(f.file()).unwrap();
    assert!(matches!(
        f.lib.add_root(&new_dir, &mut f.index),
        Err(LibraryError::Catalog(
            CatalogError::PathAlreadyIndexed { .. }
        ))
    ));
    assert!(f.index.id_for(a.path.join("x.jpg")).unwrap().is_some());
    assert_eq!(std::fs::read(f.file()).unwrap(), file_before);
    assert_eq!(f.lib.roots()[0].path, a.path);
}

#[test]
fn a_root_moved_inside_another_root_is_refused_and_reports_absent() {
    let mut f = Fx::new();
    let a = f.add("a");
    let outer = f.add("outer");
    let inner = outer.path.join("a");
    std::fs::rename(&a.path, &inner).unwrap();
    assert!(matches!(
        f.lib.add_root(&inner, &mut f.index),
        Err(LibraryError::NestedRoot { .. })
    ));
    assert_eq!(f.lib.status(&a), RootStatus::Absent);
}

#[test]
fn a_marker_from_elsewhere_keeps_its_token() {
    let mut f = Fx::new();
    let dir = f.dir("carried");
    let id = RootId::parse("fr-0123456789abcdef").unwrap();
    std::fs::write(dir.join(ROOT_MARKER_NAME), id.marker_contents()).unwrap();
    match f.lib.add_root(&dir, &mut f.index).unwrap() {
        AddOutcome::Added(root) => assert_eq!(root.id, id),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_clone_is_kept_as_two_rows_until_one_is_picked() {
    let mut f = Fx::new();
    let a = f.add("a");
    let copy = f.dir("copy");
    std::fs::copy(a.path.join(ROOT_MARKER_NAME), copy.join(ROOT_MARKER_NAME)).unwrap();
    match f.lib.add_root(&copy, &mut f.index).unwrap() {
        AddOutcome::Cloned { root, other } => {
            assert_eq!((root.id, other), (a.id.clone(), a.path.clone()));
        }
        other => panic!("{other:?}"),
    }
    let paths = vec![a.path.clone(), copy.clone()];
    let reopened = f.reopen();
    assert_eq!(
        reopened.status(&reopened.roots()[1]),
        RootStatus::Cloned {
            paths: paths.clone()
        }
    );
    assert!(f.scan().iter().all(|r| r.result
        == RootScanResult::Unavailable(RootStatus::Cloned {
            paths: paths.clone()
        })));

    assert!(matches!(
        f.lib
            .pick_root(&a.id, f.base.0.join("nowhere"), &mut f.index),
        Err(LibraryError::RootNotFound)
    ));
    assert_eq!(
        f.lib.pick_root(&a.id, &copy, &mut f.index).unwrap().path,
        copy
    );
    assert_eq!(f.reopen().roots().len(), 1);
    assert_eq!(f.lib.status(&f.lib.roots()[0]), RootStatus::Available);
}

#[test]
fn a_crash_after_the_rebase_converges_on_a_repeat_add() {
    let mut f = Fx::new();
    let a = f.add("a");
    put(&a.path.join("x.jpg"));
    f.scan();
    let id = f.index.id_for(a.path.join("x.jpg")).unwrap();
    let new_dir = f.base.0.join("moved");
    std::fs::rename(&a.path, &new_dir).unwrap();
    // The rows moved and the file did not.
    f.index.rebase_root(&a.path, &new_dir).unwrap();
    let mut lib = f.reopen();
    assert_eq!(lib.roots()[0].path, a.path);
    assert!(matches!(
        lib.add_root(&new_dir, &mut f.index).unwrap(),
        AddOutcome::Relocated { .. }
    ));
    assert_eq!(f.index.id_for(new_dir.join("x.jpg")).unwrap(), id);
    assert_eq!(f.reopen().roots()[0].path, new_dir);
}

#[test]
fn a_crash_after_the_delete_leaves_a_root_a_scan_repairs() {
    let mut f = Fx::new();
    let a = f.add("a");
    put(&a.path.join("x.jpg"));
    f.scan();
    // The rows went and the file did not.
    f.index.delete_under_root(&a.path).unwrap();
    assert_eq!(f.index.count().unwrap(), 0);
    let lib = f.reopen();
    assert_eq!(lib.roots(), std::slice::from_ref(&a));
    lib.scan_blocking(&mut f.index, ScanOptions::library_default(), |_| {})
        .unwrap();
    assert_eq!(f.index.count().unwrap(), 1);
}

#[test]
fn remove_leaves_every_file_and_works_offline() {
    let mut f = Fx::new();
    let a = f.add("a");
    let b = f.add("b");
    let photo = a.path.join("x.jpg");
    let sidecar = a.path.join(".fotella.ini");
    put(&photo);
    std::fs::write(&sidecar, b"[x]\n").unwrap();
    put(&b.path.join("y.jpg"));
    f.scan();
    assert_eq!(f.index.count().unwrap(), 2);

    assert_eq!(
        f.lib.remove_root(&a.id, &mut f.index).unwrap(),
        vec![s(&photo)]
    );
    assert!(photo.exists() && sidecar.exists());
    assert!(a.path.join(ROOT_MARKER_NAME).exists());
    assert_eq!(f.reopen().roots(), std::slice::from_ref(&b));

    std::fs::rename(&b.path, f.base.0.join("offline")).unwrap();
    assert_eq!(f.lib.remove_root(&b.id, &mut f.index).unwrap().len(), 1);
    assert!(f.reopen().roots().is_empty());
    assert!(matches!(
        f.lib.remove_root(&b.id, &mut f.index),
        Err(LibraryError::RootNotFound)
    ));

    // Re-adding reuses the token.
    match f.lib.add_root(&a.path, &mut f.index).unwrap() {
        AddOutcome::Added(root) => assert_eq!(root.id, a.id),
        other => panic!("{other:?}"),
    }
}

// Reopen (17.8).

#[test]
fn status_reports_every_row_of_the_table() {
    let mut f = Fx::new();
    let a = f.add("a");
    assert_eq!(f.lib.status(&a), RootStatus::Available);

    let marker = a.path.join(ROOT_MARKER_NAME);
    let other = RootId::parse("fr-00000000000000aa").unwrap();
    std::fs::write(&marker, other.marker_contents()).unwrap();
    assert_eq!(
        f.lib.status(&a),
        RootStatus::TokenMismatch {
            found: other.clone()
        }
    );
    let roots = f.scan();
    assert_eq!(
        roots[0].result,
        RootScanResult::Unavailable(RootStatus::TokenMismatch { found: other })
    );

    std::fs::write(&marker, b"garbage").unwrap();
    assert_eq!(f.lib.status(&a), RootStatus::MarkerUnreadable);
    std::fs::remove_file(&marker).unwrap();
    assert_eq!(f.lib.status(&a), RootStatus::MarkerMissing);
    std::fs::remove_dir_all(&a.path).unwrap();
    assert_eq!(f.lib.status(&a), RootStatus::Absent);
    std::fs::write(&a.path, b"now a file").unwrap();
    assert_eq!(f.lib.status(&a), RootStatus::Absent);
    assert_eq!(f.lib.roots().len(), 1, "no status removes a row");
}

// An error in one root leaves the others to run (17.3).

#[cfg(unix)]
#[test]
fn an_error_in_one_root_is_failed_and_later_roots_still_run() {
    let mut f = Fx::new();
    let a = f.add("a");
    let b = f.add("b");
    put(&b.path.join("y.jpg"));
    // Searchable, so the marker still reads and the root is Available, but not
    // listable: the walk's start fails at depth 0, which is the pass failing.
    let _mode = Mode::set(&a.path, 0o111);
    if !listing_is_refused(&a.path) {
        return;
    }
    assert_eq!(f.lib.status(&a), RootStatus::Available);
    let roots = f.scan();
    assert!(matches!(roots[0].result, RootScanResult::Failed(_)));
    assert_eq!(scanned(&roots[1].result).0.stop, ScanStop::Complete);
    assert_eq!(f.index.count().unwrap(), 1);
}

// Unreadable descendants (17.1 and 17.4).

#[cfg(unix)]
#[test]
fn a_root_that_cannot_be_listed_is_an_error_and_not_a_skip() {
    let t = tempdir();
    let _mode = Mode::set(&t.0, 0o111);
    if !listing_is_refused(&t.0) {
        return;
    }
    let result = Scanner::with_defaults().scan_each(&t.0, |_| Ok(()));
    assert!(matches!(result, Err(CatalogError::Io { .. })), "{result:?}");
}

#[cfg(unix)]
#[test]
fn an_unreadable_subdirectory_is_skipped_counted_and_reported() {
    let t = tempdir();
    put(&t.0.join("a.jpg"));
    put(&t.0.join("z/b.jpg"));
    let locked = t.0.join("locked");
    put(&locked.join("hidden.jpg"));
    let _mode = Mode::set(&locked, 0o000);
    if !listing_is_refused(&locked) {
        return;
    }
    let mut seen = Vec::new();
    let end = Scanner::with_defaults()
        .scan_each(&t.0, |p| {
            seen.push(p.path);
            Ok(())
        })
        .unwrap();
    seen.sort();
    assert_eq!(end.stop, ScanStop::Complete);
    assert_eq!(seen, vec![t.0.join("a.jpg"), t.0.join("z/b.jpg")]);
    assert_eq!(end.photos, 2);
    assert_eq!(end.unreadable, vec![locked]);
    // a.jpg, z, z/b.jpg, and the locked directory twice: its entry, its failure.
    assert_eq!(end.walked, 5);
}

#[cfg(unix)]
#[test]
fn plain_scan_still_refuses_an_unreadable_subdirectory() {
    let t = tempdir();
    put(&t.0.join("a.jpg"));
    let locked = t.0.join("locked");
    std::fs::create_dir_all(&locked).unwrap();
    let _mode = Mode::set(&locked, 0o000);
    if !listing_is_refused(&locked) {
        return;
    }
    match Scanner::with_defaults().scan(&t.0) {
        Err(CatalogError::Io { path, .. }) => assert_eq!(path, locked),
        other => panic!("expected the unreadable path as an error, got {other:?}"),
    }
}

#[cfg(unix)]
#[test]
fn a_tree_of_unreadable_entries_obeys_its_bound() {
    let t = tempdir();
    let mut modes = Vec::new();
    for name in ["a", "b", "c"] {
        let dir = t.0.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        modes.push(Mode::set(&dir, 0o000));
    }
    if !listing_is_refused(&t.0.join("a")) {
        return;
    }
    // The second count is the first directory's read failure, so this stops in
    // the failure branch and the bound check there is what stops it.
    let end = Scanner::new(bounded(2))
        .scan_each(&t.0, |_| Ok(()))
        .unwrap();
    assert_eq!((end.stop, end.walked), (ScanStop::Truncated, 2));
    assert_eq!(end.unreadable.len(), 1);
    let end = Scanner::with_defaults()
        .scan_each(&t.0, |_| Ok(()))
        .unwrap();
    assert_eq!((end.stop, end.walked), (ScanStop::Complete, 6));
    assert_eq!(end.unreadable.len(), 3);
}

#[cfg(unix)]
#[test]
fn a_metadata_error_on_a_descendant_skips_the_photo_and_reports_it() {
    let t = tempdir();
    put(&t.0.join("a.jpg"));
    let dir = t.0.join("listable");
    let photo = dir.join("x.jpg");
    put(&photo);
    // Listable but not searchable: the name is listed and its stat is refused.
    let _mode = Mode::set(&dir, 0o444);
    if std::fs::symlink_metadata(&photo).is_ok() {
        return;
    }
    let mut seen = Vec::new();
    let end = Scanner::with_defaults()
        .scan_each(&t.0, |p| {
            seen.push(p.path);
            Ok(())
        })
        .unwrap();
    assert_eq!(end.stop, ScanStop::Complete);
    assert_eq!(seen, vec![t.0.join("a.jpg")]);
    assert_eq!(end.unreadable, vec![photo]);
    assert_eq!((end.walked, end.photos), (3, 1));
}

#[cfg(unix)]
#[test]
fn a_gone_file_under_a_searchable_unlisted_directory_keeps_its_row() {
    let mut f = Fx::new();
    let a = f.add("a");
    let dir = a.path.join("unlisted");
    let stays = dir.join("stays.jpg");
    let gone = dir.join("gone.jpg");
    put(&stays);
    put_bytes(&gone, b"\xff\xd8\xff\xe0\0\x10JFIF\0 another size");
    let ghost = a.path.join("ghost.jpg");
    put_bytes(&ghost, b"\xff\xd8\xff\xe0\0\x10JFIF\0 a third size here");
    f.scan();
    assert_eq!(f.index.count().unwrap(), 3);
    // The unlink comes first, because a mode-0111 directory refuses it.
    std::fs::remove_file(&gone).unwrap();
    std::fs::remove_file(&ghost).unwrap();
    let _mode = Mode::set(&dir, 0o111);
    if !listing_is_refused(&dir) {
        return;
    }
    // The stat answers NotFound here, so only the unread rule can keep the row.
    assert!(
        std::fs::symlink_metadata(&gone).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    );
    let roots = f.scan();
    let (end, _, pruned) = scanned(&roots[0].result);
    assert_eq!(end.stop, ScanStop::Complete);
    assert_eq!(end.unreadable, vec![dir]);
    // The reconcile ran: the row outside the unread directory is pruned.
    assert_eq!(pruned, &vec![s(&ghost)]);
    assert!(f.index.id_for(&gone).unwrap().is_some());
    assert!(f.index.id_for(&stays).unwrap().is_some());
}

#[cfg(unix)]
#[test]
fn a_row_under_an_unread_directory_is_not_relinked_away() {
    let mut f = Fx::new();
    let a = f.add("a");
    let dir = a.path.join("unlisted");
    let old = dir.join("x.jpg");
    put(&old);
    f.scan();
    f.index.hash_pending(10).unwrap();
    let before = f.index.photo(&old).unwrap().unwrap();
    assert!(before.content_hash.is_some());
    // The same bytes under the same name elsewhere: without the unread rule this
    // is a textbook move, and the row would leave the unread directory.
    let new = a.path.join("elsewhere/x.jpg");
    std::fs::create_dir_all(new.parent().unwrap()).unwrap();
    std::fs::rename(&old, &new).unwrap();
    let _mode = Mode::set(&dir, 0o111);
    if !listing_is_refused(&dir) {
        return;
    }
    let roots = f.scan();
    let (end, relinked, pruned) = scanned(&roots[0].result);
    assert_eq!(end.unreadable, vec![dir]);
    assert_eq!((relinked, pruned.len()), (0, 0));
    assert_eq!(f.index.id_for(&old).unwrap(), Some(before.id));
    let added = f.index.id_for(&new).unwrap().unwrap();
    assert_ne!(added, before.id);
}

// The yield seam (17.5) and ScanActive (17.7).

#[test]
fn a_spawned_scan_never_blocks_its_handle_and_refuses_writes_until_joined() {
    let mut f = Fx::new();
    let a = f.add("a");
    let moved_from = a.path.clone();
    put(&a.path.join("x.jpg"));
    let (entered_tx, entered_rx) = mpsc::channel();
    let (gate_tx, gate_rx) = mpsc::channel::<()>();
    let handle = f.lib.spawn_scan_with_hook(
        f.db(),
        ScanOptions::library_default(),
        Box::new(move |_| {
            let _ = entered_tx.send(());
            let _ = gate_rx.recv();
        }),
    );
    entered_rx.recv().unwrap();

    // The worker is held at the gate, so each of these returning at all is the
    // proof they do not wait for it.
    assert!(!handle.is_finished());
    let report = handle.try_progress().expect("the first report was sent");
    assert_eq!(report.root, a.id);
    assert_eq!((report.committed, report.photos), (1, 1));
    assert!(handle.try_progress().is_none());
    // A committed row is visible to another connection.
    assert_eq!(f.index.count().unwrap(), 1);

    assert!(matches!(
        f.lib.remove_root(&a.id, &mut f.index),
        Err(LibraryError::ScanActive)
    ));
    assert!(matches!(
        f.lib.pick_root(&a.id, &a.path, &mut f.index),
        Err(LibraryError::ScanActive)
    ));
    assert!(matches!(
        f.lib
            .scan_blocking(&mut f.index, ScanOptions::library_default(), |_| {}),
        Err(LibraryError::ScanActive)
    ));
    let new_dir = f.base.0.join("moved");
    std::fs::rename(&moved_from, &new_dir).unwrap();
    assert!(matches!(
        f.lib.add_root(&new_dir, &mut f.index),
        Err(LibraryError::ScanActive)
    ));
    std::fs::rename(&new_dir, &moved_from).unwrap();
    assert_eq!(f.index.count().unwrap(), 1, "the refusals wrote nothing");

    handle.cancel();
    drop(gate_tx);
    let report = handle.join().unwrap();
    assert_eq!(scanned(&report.roots[0].result).0.stop, ScanStop::Cancelled);

    // Cleared after join.
    assert_eq!(f.lib.pick_root(&a.id, &a.path, &mut f.index).unwrap(), a);
    f.lib.remove_root(&a.id, &mut f.index).unwrap();
}

#[test]
fn a_panic_on_the_scan_thread_comes_back_from_join_and_clears_the_guard() {
    let mut f = Fx::new();
    let a = f.add("a");
    put(&a.path.join("x.jpg"));
    let handle = f.lib.spawn_scan_with_hook(
        f.db(),
        ScanOptions::library_default(),
        Box::new(|_| panic!("held wrong")),
    );
    match handle.join() {
        Err(LibraryError::Io { source, .. }) => {
            assert!(source.to_string().contains("held wrong"));
        }
        other => panic!("{other:?}"),
    }
    f.lib.remove_root(&a.id, &mut f.index).unwrap();
}

#[test]
fn a_spawned_scan_runs_to_completion_on_its_own_connection() {
    let mut f = Fx::new();
    let a = f.add("a");
    put(&a.path.join("x.jpg"));
    let handle = f.lib.spawn_scan(f.db(), ScanOptions::library_default());
    let report = handle.join().unwrap();
    assert_eq!(scanned(&report.roots[0].result).0.stop, ScanStop::Complete);
    assert_eq!(f.index.count().unwrap(), 1);
}

// A bound of zero (17.1).

#[test]
fn a_zero_bound_truncates_at_zero_with_no_photos() {
    let t = walked_tree(3);
    let mut seen = 0;
    let end = Scanner::new(bounded(0))
        .scan_each(&t.0, |_| {
            seen += 1;
            Ok(())
        })
        .unwrap();
    assert_eq!(end.stop, ScanStop::Truncated);
    assert_eq!((end.walked, end.photos, seen), (0, 0, 0));
    // Before the root is opened, so a missing root is not an error here.
    let gone = t.0.join("not-there");
    let end = Scanner::new(bounded(0))
        .scan_each(&gone, |_| Ok(()))
        .unwrap();
    assert_eq!((end.stop, end.walked), (ScanStop::Truncated, 0));
}

#[test]
fn a_token_already_set_wins_over_a_zero_bound() {
    let t = walked_tree(3);
    let (mut options, token) = cancel_options();
    options.max_entries = Some(0);
    token.cancel();
    let end = Scanner::new(options).scan_each(&t.0, |_| Ok(())).unwrap();
    assert_eq!(end.stop, ScanStop::Cancelled);
    assert_eq!((end.walked, end.photos), (0, 0));
}

#[test]
fn a_library_scan_with_a_zero_bound_commits_and_prunes_nothing() {
    let mut f = Fx::new();
    let a = f.add("a");
    put(&a.path.join("new.jpg"));
    // A row for a file that is not on disk: a prune would remove it.
    let ghost = a.path.join("ghost.jpg");
    f.index
        .upsert(&ScannedPhoto {
            path: ghost.clone(),
            size: 1,
            modified: None,
            extension: "jpg".into(),
        })
        .unwrap();
    let roots = f.scan_with(bounded(0), |_| {});
    let (end, relinked, pruned) = scanned(&roots[0].result);
    assert_eq!((end.stop, end.walked), (ScanStop::Truncated, 0));
    assert_eq!((relinked, pruned.len()), (0, 0));
    assert_eq!(f.index.all_paths().unwrap(), vec![s(&ghost)]);
}

// Picking a clone moves the dropped rows (contract section 17.7).

/// A root with real photos scanned, and a clone of it in a second directory.
fn cloned_pair(f: &mut Fx, photos: usize) -> (LibraryRoot, PathBuf) {
    let a = f.add("a");
    for i in 0..photos {
        put(&a.path.join(format!("sub/{i}.jpg")));
    }
    f.scan();
    let copy = f.dir("copy");
    std::fs::copy(a.path.join(ROOT_MARKER_NAME), copy.join(ROOT_MARKER_NAME)).unwrap();
    assert!(matches!(
        f.lib.add_root(&copy, &mut f.index).unwrap(),
        AddOutcome::Cloned { .. }
    ));
    (a, copy)
}

#[test]
fn picking_a_clone_moves_the_dropped_rows_keeping_ids() {
    let mut f = Fx::new();
    let (a, copy) = cloned_pair(&mut f, 3);
    let before: Vec<(String, i64)> = (0..3)
        .map(|i| {
            let old = a.path.join(format!("sub/{i}.jpg"));
            (
                format!("sub/{i}.jpg"),
                f.index.id_for(&old).unwrap().unwrap(),
            )
        })
        .collect();
    f.lib.pick_root(&a.id, &copy, &mut f.index).unwrap();
    for (rel, id) in &before {
        assert_eq!(f.index.id_for(copy.join(rel)).unwrap(), Some(*id));
    }
    let paths = f.index.all_paths().unwrap();
    assert_eq!(paths.len(), 3);
    assert!(paths.iter().all(|p| Path::new(p).starts_with(&copy)));
    assert!(!paths.iter().any(|p| Path::new(p).starts_with(&a.path)));
    assert_eq!(f.reopen().roots().len(), 1);
}

#[test]
fn picking_a_clone_after_a_collision_deletes_only_the_colliding_row() {
    let mut f = Fx::new();
    let (a, copy) = cloned_pair(&mut f, 2);
    f.index.hash_pending(10).unwrap();
    let collides = f.index.photo(a.path.join("sub/0.jpg")).unwrap().unwrap();
    let moves = f.index.photo(a.path.join("sub/1.jpg")).unwrap().unwrap();
    assert!(moves.content_hash.is_some(), "the hash fixture did not run");
    f.index
        .upsert(&ScannedPhoto {
            path: copy.join("sub/0.jpg"),
            size: 1,
            modified: None,
            extension: "jpg".into(),
        })
        .unwrap();
    let kept_id = f.index.id_for(copy.join("sub/0.jpg")).unwrap().unwrap();
    {
        let conn = rusqlite::Connection::open(f.db()).unwrap();
        for id in [collides.id, moves.id, kept_id] {
            conn.execute(
                "INSERT INTO photo_keywords(photo_id, keyword) VALUES (?1, 'k')",
                [id],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO album_members(photo_id, album) VALUES (?1, 'al')",
                [id],
            )
            .unwrap();
        }
    }

    f.lib.pick_root(&a.id, &copy, &mut f.index).unwrap();

    let mut paths = f.index.all_paths().unwrap();
    paths.sort();
    assert_eq!(
        paths,
        vec![s(&copy.join("sub/0.jpg")), s(&copy.join("sub/1.jpg"))]
    );
    // The colliding photo: the kept row stands, with its own id.
    let stands = f.index.photo(copy.join("sub/0.jpg")).unwrap().unwrap();
    assert_eq!(stands.id, kept_id);
    assert_ne!(stands.id, collides.id);
    // The other photo: moved, with its own id and hash.
    let moved = f.index.photo(copy.join("sub/1.jpg")).unwrap().unwrap();
    assert_eq!(
        (moved.id, &moved.content_hash),
        (moves.id, &moves.content_hash)
    );
    // Child rows follow the id. Those of the deleted row go with it.
    let conn = rusqlite::Connection::open(f.db()).unwrap();
    let children = |id: i64| -> (i64, i64) {
        let count = |table: &str| {
            conn.query_row(
                &format!("SELECT count(*) FROM {table} WHERE photo_id = ?1"),
                [id],
                |r| r.get(0),
            )
            .unwrap()
        };
        (count("photo_keywords"), count("album_members"))
    };
    assert_eq!(children(moved.id), (1, 1));
    assert_eq!(children(kept_id), (1, 1));
    assert_eq!(children(collides.id), (0, 0));
    assert_eq!(f.reopen().roots().len(), 1);
}

#[test]
fn a_per_row_rebase_inside_its_own_tree_deletes_nothing() {
    let mut index = CatalogIndex::open_in_memory().unwrap();
    for p in ["/n/x.jpg", "/n/n/x.jpg"] {
        index
            .upsert(&ScannedPhoto {
                path: native(p),
                size: 1,
                modified: None,
                extension: "jpg".into(),
            })
            .unwrap();
    }
    let first = index.id_for(native("/n/x.jpg")).unwrap();
    let second = index.id_for(native("/n/n/x.jpg")).unwrap();
    // /n/x.jpg lands on /n/n/x.jpg, which is itself moving, so it frees up.
    let (moved, deleted) = index
        .rebase_or_delete_root(&native("/n"), &native("/n/n"))
        .unwrap();
    assert_eq!((moved, deleted.len()), (2, 0));
    assert_eq!(index.id_for(native("/n/n/x.jpg")).unwrap(), first);
    assert_eq!(index.id_for(native("/n/n/n/x.jpg")).unwrap(), second);
}

#[test]
fn a_rebased_row_is_the_row_a_later_scan_finds() {
    let mut f = Fx::new();
    let a = f.add("a");
    let file = a.path.join("sub").join("deep").join("x.jpg");
    put(&file);
    f.scan();
    let id = f.index.id_for(&file).unwrap().unwrap();
    let moved = f.base.0.join("moved");
    std::fs::rename(&a.path, &moved).unwrap();
    f.index.rebase_root(&a.path, &moved).unwrap();

    // The rebased text is exactly what a walk of the new root produces.
    let walked: Vec<String> = Scanner::new(ScanOptions::library_default())
        .scan(&moved)
        .unwrap()
        .iter()
        .map(|photo| s(&photo.path))
        .collect();
    assert_eq!(f.index.all_paths().unwrap(), walked);

    // So the scan updates that row and adds none.
    assert!(matches!(
        f.lib.add_root(&moved, &mut f.index).unwrap(),
        AddOutcome::Relocated { .. }
    ));
    f.scan();
    assert_eq!(f.index.count().unwrap(), 1);
    assert_eq!(f.index.id_for(&walked[0]).unwrap(), Some(id));
}

#[test]
fn a_per_row_rebase_reports_what_it_moved_and_deleted() {
    let mut f = Fx::new();
    let (a, copy) = cloned_pair(&mut f, 2);
    f.index
        .upsert(&ScannedPhoto {
            path: copy.join("sub/0.jpg"),
            size: 1,
            modified: None,
            extension: "jpg".into(),
        })
        .unwrap();
    let (moved, deleted) = f.index.rebase_or_delete_root(&a.path, &copy).unwrap();
    assert_eq!(moved, 1);
    assert_eq!(deleted, vec![s(&a.path.join("sub/0.jpg"))]);
    // A repeat finds nothing left under the dropped path.
    let (moved, deleted) = f.index.rebase_or_delete_root(&a.path, &copy).unwrap();
    assert_eq!((moved, deleted.len()), (0, 0));
    // The same path is not a move, and it must not read as a collision.
    let (moved, deleted) = f.index.rebase_or_delete_root(&copy, &copy).unwrap();
    assert_eq!((moved, deleted.len()), (0, 0));
    assert_eq!(f.index.count().unwrap(), 2);
}

#[test]
fn a_crash_between_the_pick_rows_and_the_file_converges_on_a_repeat() {
    let mut f = Fx::new();
    let (a, copy) = cloned_pair(&mut f, 2);
    let id = f.index.id_for(a.path.join("sub/0.jpg")).unwrap().unwrap();
    // The rows moved and the file did not.
    f.index.rebase_root(&a.path, &copy).unwrap();
    let mut lib = f.reopen();
    assert_eq!(lib.roots().len(), 2);
    lib.pick_root(&a.id, &copy, &mut f.index).unwrap();
    assert_eq!(f.reopen().roots().len(), 1);
    assert_eq!(f.reopen().roots()[0].path, copy);
    assert_eq!(f.index.id_for(copy.join("sub/0.jpg")).unwrap(), Some(id));
    assert_eq!(f.index.count().unwrap(), 2);
}

// Progress, truncation and case (contract sections 17.3, 17.5 and 17.7).

#[test]
fn a_photo_free_scan_still_reports_walking_progress() {
    let mut f = Fx::new();
    let a = f.add("a");
    let n = SCAN_PROGRESS_ENTRIES as usize + 100;
    for i in 0..n {
        std::fs::write(a.path.join(format!("{i}.txt")), b"notes").unwrap();
    }
    let mut reports = Vec::new();
    f.scan_with(ScanOptions::library_default(), |p| reports.push(p));
    let walking: Vec<_> = reports
        .iter()
        .filter(|p| p.phase == ScanPhase::Walking)
        .collect();
    assert!(!walking.is_empty(), "no Walking report");
    for p in &walking {
        assert_eq!(p.photos, 0);
        assert_eq!(p.walked % SCAN_PROGRESS_ENTRIES, 0, "walked {}", p.walked);
    }
    assert_eq!(f.index.count().unwrap(), 0);
}

#[test]
fn a_truncation_across_a_batch_boundary_commits_both_batches() {
    let mut f = Fx::new();
    let a = f.add("a");
    let total = SCAN_BATCH_PHOTOS + 44;
    for i in 0..total {
        put(&a.path.join(format!("{i}.jpg")));
    }
    // A row for a file that is not on disk: a prune would remove it.
    let ghost = a.path.join("ghost.jpg");
    f.index
        .upsert(&ScannedPhoto {
            path: ghost.clone(),
            size: 1,
            modified: None,
            extension: "jpg".into(),
        })
        .unwrap();
    let bound = SCAN_BATCH_PHOTOS as u64 + 30;
    assert!(bound < total as u64);
    let roots = f.scan_with(bounded(bound), |_| {});
    let (end, relinked, pruned) = scanned(&roots[0].result);
    assert_eq!(end.stop, ScanStop::Truncated);
    assert_eq!(end.walked, bound);
    assert!(
        end.photos > SCAN_BATCH_PHOTOS as u64,
        "photos {}",
        end.photos
    );
    // The first full batch and the batch in hand, plus the ghost row.
    assert_eq!(f.index.count().unwrap(), end.photos + 1);
    assert_eq!((relinked, pruned.len()), (0, 0));
    assert!(f.index.id_for(&ghost).unwrap().is_some());
}

#[test]
fn a_differently_cased_duplicate_is_already_present_or_not_a_directory() {
    let mut f = Fx::new();
    let a = f.add("abc");
    let file_before = std::fs::read(f.file()).unwrap();
    let alt = f.base.0.join("ABC");
    let same = std::fs::canonicalize(&alt).is_ok_and(|c| c == a.path)
        || matches!(
            (
                fotella_core::durable::file_key(&alt),
                fotella_core::durable::file_key(&a.path)
            ),
            (Ok(x), Ok(y)) if x == y
        );
    let outcome = f.lib.add_root(&alt, &mut f.index);
    if same {
        match outcome.unwrap() {
            AddOutcome::AlreadyPresent(row) => assert_eq!(row, a),
            other => panic!("{other:?}"),
        }
    } else {
        assert!(matches!(outcome, Err(LibraryError::NotADirectory)));
    }
    assert_eq!(std::fs::read(f.file()).unwrap(), file_before);
    assert_eq!(f.lib.roots().len(), 1);
}

#[test]
fn a_differently_cased_nested_add_is_refused() {
    let mut f = Fx::new();

    // A child spelled in another case of a root.
    let outer = f.add("abc");
    std::fs::create_dir_all(outer.path.join("sub")).unwrap();
    let alt_child = f.base.0.join("ABC").join("sub");
    let folds = std::fs::metadata(&alt_child).is_ok_and(|m| m.is_dir());
    let outcome = f.lib.add_root(&alt_child, &mut f.index);
    if folds {
        assert!(
            matches!(outcome, Err(LibraryError::NestedRoot { .. })),
            "a child spelled in another case must be refused: {outcome:?}"
        );
    } else {
        assert!(matches!(outcome, Err(LibraryError::NotADirectory)));
    }
    assert!(!outer.path.join("sub").join(ROOT_MARKER_NAME).exists());
    assert_eq!(f.lib.roots().len(), 1);

    // A parent spelled in another case of a root.
    let inner_parent = f.dir("up");
    let inner = inner_parent.join("child");
    std::fs::create_dir_all(&inner).unwrap();
    match f.lib.add_root(&inner, &mut f.index).unwrap() {
        AddOutcome::Added(_) => {}
        other => panic!("expected Added, got {other:?}"),
    }
    let file_before = std::fs::read(f.file()).unwrap();
    let alt_parent = f.base.0.join("UP");
    let folds = std::fs::metadata(&alt_parent).is_ok_and(|m| m.is_dir());
    let outcome = f.lib.add_root(&alt_parent, &mut f.index);
    if folds {
        assert!(
            matches!(outcome, Err(LibraryError::NestedRoot { .. })),
            "a parent spelled in another case must be refused: {outcome:?}"
        );
    } else {
        assert!(matches!(outcome, Err(LibraryError::NotADirectory)));
    }
    assert!(!inner_parent.join(ROOT_MARKER_NAME).exists());
    assert_eq!(std::fs::read(f.file()).unwrap(), file_before);
    assert_eq!(f.lib.roots().len(), 2);
}

#[cfg(unix)]
#[test]
fn a_row_whose_stat_is_denied_is_kept_not_pruned() {
    let mut f = Fx::new();
    let root = f.add("abc");
    let locked = root.path.join("locked");
    let photo = locked.join("x.jpg");
    put(&photo);
    let ghost = root.path.join("ghost.jpg");
    put_bytes(&ghost, b"\xff\xd8\xff\xe0\0\x10JFIF\0 another size");
    let reports = f.scan();
    assert_eq!(scanned(&reports[0].result).0.stop, ScanStop::Complete);
    assert!(f.index.photo(&photo).unwrap().is_some());
    std::fs::remove_file(&ghost).unwrap();

    let _mode = Mode::set(&locked, 0o000);
    // Root can stat through a mode-000 directory, so nothing is proved there.
    let denied = std::fs::symlink_metadata(&photo)
        .is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied);
    if denied {
        // The directory fails the walk's read and the pass still completes.
        let reports = f.scan();
        let (end, _, pruned) = scanned(&reports[0].result);
        assert_eq!(end.stop, ScanStop::Complete);
        assert_eq!(end.unreadable, vec![locked.clone()]);
        // The reconcile ran: the row outside the locked directory is pruned.
        assert_eq!(pruned, &vec![s(&ghost)]);
        assert!(f.index.photo(&photo).unwrap().is_some());
    }
}

/// The unread rule also protects a denied row, so the absence rule is isolated
/// here: an excluded directory is not walked and so is not reported unreadable,
/// and the reconcile decides from the stat alone (17.4).
#[cfg(unix)]
#[test]
fn a_denied_stat_in_an_excluded_directory_is_not_an_absent_file() {
    let mut f = Fx::new();
    let root = f.add("abc");
    let locked = root.path.join("locked");
    let photo = locked.join("x.jpg");
    put(&photo);
    f.scan();
    let _mode = Mode::set(&locked, 0o000);
    let denied = std::fs::symlink_metadata(&photo)
        .is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied);
    if denied {
        let reports = f.scan_with(ScanOptions::library_default().exclude("locked"), |_| {});
        let (end, _, pruned) = scanned(&reports[0].result);
        assert_eq!(end.stop, ScanStop::Complete);
        assert!(end.unreadable.is_empty());
        assert!(pruned.is_empty(), "a denied stat is not an absent file");
        assert!(f.index.photo(&photo).unwrap().is_some());
    }
}

#[test]
fn a_marker_lost_before_the_relink_writes_nothing() {
    let mut f = Fx::new();
    let a = f.add("a");
    let old = a.path.join("one/x.jpg");
    let new = a.path.join("two/x.jpg");
    put(&old);
    f.scan();
    std::fs::create_dir_all(new.parent().unwrap()).unwrap();
    std::fs::rename(&old, &new).unwrap();
    // The first reconcile report comes before the relink transaction.
    let mut reconciles = 0;
    let roots = f.scan_with(ScanOptions::library_default(), |p| {
        if p.phase == ScanPhase::Reconciling {
            reconciles += 1;
            if reconciles == 1 {
                std::fs::remove_file(a.path.join(ROOT_MARKER_NAME)).unwrap();
            }
        }
    });
    match &roots[0].result {
        RootScanResult::Failed(text) => assert!(text.contains("unavailable"), "{text}"),
        other => panic!("expected Failed, got {other:?}"),
    }
    assert!(f.index.id_for(&old).unwrap().is_some(), "the old row stays");
    assert!(
        f.index.id_for(&new).unwrap().is_none(),
        "the relink wrote its deferred path after the marker was lost"
    );
}

#[test]
fn the_roots_file_is_written_when_its_folder_does_not_exist_yet() {
    let t = tempdir();
    let photos = t.0.join("photos");
    std::fs::create_dir_all(&photos).unwrap();
    let file = t.0.join("config").join("fotella").join(LIBRARY_FILE_NAME);
    let mut index = CatalogIndex::open(t.0.join("index.db")).unwrap();
    let mut library = Library::open(&file).unwrap();
    assert!(matches!(
        library.add_root(&photos, &mut index).unwrap(),
        AddOutcome::Added(..)
    ));
    let again = Library::open(&file).unwrap();
    assert_eq!(again.roots().len(), 1);
    assert!(again.roots()[0].path.ends_with("photos"));
}
