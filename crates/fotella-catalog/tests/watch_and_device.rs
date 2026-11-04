//! The watcher engine and the device interface (Phase 3 contract sections 9,
//! 9.1 and 18). Mapping tests feed each backend's event shape to the translator,
//! so all three run on any platform; the two `real_` tests use this machine's
//! own watcher, with long timeouts and no assertion on anything but arrival.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fotella_catalog::device::{
    Device, DeviceError, DeviceEvent, DeviceInterface, DirectDevice, DirectProtocol, Discovery,
    VolumeSource,
};
use fotella_catalog::watch::{raw_queue, Translator};
use fotella_catalog::{
    apply_rename, is_watch_ignored, is_watch_ignored_path, staging_name, AddOutcome, CatalogError,
    CatalogIndex, Library, LibraryError, LibraryRoot, RenameApplied, RootScanResult,
    RootWatchState, ScanOptions, ScanStop, ScannedPhoto, ShootId, WatchAction, WatchError,
    WatchKind, WatchService, RENAME_PAIR_WINDOW, ROOT_PROBE_INTERVAL,
};
use notify::event::{
    AccessKind, AccessMode, CreateKind, DataChange, Flag, MetadataKind, ModifyKind, RemoveKind,
    RenameMode,
};
use notify::{Event, EventKind};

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
        "fotella-watch-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&path).unwrap();
    TempDir(std::fs::canonicalize(&path).unwrap())
}

const JPEG: &[u8] = b"\xff\xd8\xff\xe0\0\x10JFIF\0 padding padding padding";

fn put(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, JPEG).unwrap();
}

/// A fake [`VolumeSource`] whose answers the test changes.
#[derive(Default)]
struct FakeVolumes {
    volumes: Mutex<Vec<PathBuf>>,
    direct: Mutex<Vec<DirectDevice>>,
    fail: Mutex<bool>,
}

impl VolumeSource for FakeVolumes {
    fn mounted_volumes(&self) -> io::Result<Vec<PathBuf>> {
        if *self.fail.lock().unwrap() {
            return Err(io::Error::other("mount table unreadable"));
        }
        Ok(self.volumes.lock().unwrap().clone())
    }

    fn direct_devices(&self) -> io::Result<Vec<DirectDevice>> {
        Ok(self.direct.lock().unwrap().clone())
    }
}

/// A directory with a marked root in it, and a translator for that root.
struct Fx {
    base: TempDir,
    root: LibraryRoot,
    volumes: Arc<FakeVolumes>,
    t: Translator,
    now: Instant,
}

impl Fx {
    fn new() -> Fx {
        Fx::with_options(ScanOptions::library_default())
    }

    fn with_options(options: ScanOptions) -> Fx {
        let base = tempdir();
        let db = base.0.join("db");
        std::fs::create_dir_all(&db).unwrap();
        let mut index = CatalogIndex::open(db.join("catalog.db")).unwrap();
        let mut library = Library::beside(db.join("catalog.db")).unwrap();
        let dir = base.0.join("volumes").join("Card").join("Photos");
        std::fs::create_dir_all(&dir).unwrap();
        let AddOutcome::Added(root) = library.add_root(&dir, &mut index).unwrap() else {
            panic!("a new root");
        };
        let volumes = Arc::new(FakeVolumes::default());
        let t = Translator::new(
            &root,
            options,
            Arc::clone(&volumes) as Arc<dyn VolumeSource>,
        );
        Fx {
            base,
            root,
            volumes,
            t,
            now: Instant::now(),
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path.join(name)
    }

    fn feed(&mut self, event: Event) {
        self.t.feed(Ok(event), self.now);
    }

    /// Everything deliverable without waiting.
    fn ready(&mut self) -> Vec<WatchKind> {
        self.t.take_ready(self.now)
    }

    /// Everything, with every held half past its window.
    fn after_window(&mut self) -> Vec<WatchKind> {
        self.now += RENAME_PAIR_WINDOW;
        self.t.take_ready(self.now)
    }

    /// One due probe. Returns the path to arm, if the root was located.
    fn probe(&mut self) -> Option<PathBuf> {
        self.now += ROOT_PROBE_INTERVAL;
        self.t.tick(self.now)
    }
}

fn ev(kind: EventKind, path: &Path) -> Event {
    Event::new(kind).add_path(path.to_path_buf())
}

fn name(mode: RenameMode) -> EventKind {
    EventKind::Modify(ModifyKind::Name(mode))
}

// --- Each kind's mapping ---

#[test]
fn created_maps_for_a_media_file_only() {
    let mut f = Fx::new();
    let photo = f.path("a.jpg");
    put(&photo);
    let notes = f.path("notes.txt");
    std::fs::write(&notes, "words").unwrap();
    f.feed(ev(EventKind::Create(CreateKind::File), &photo));
    f.feed(ev(EventKind::Create(CreateKind::Any), &notes));
    assert_eq!(f.ready(), vec![WatchKind::Created { path: photo }]);
}

#[test]
fn created_for_a_path_already_gone_is_dropped() {
    let mut f = Fx::new();
    let gone = f.path("gone.jpg");
    f.feed(ev(EventKind::Create(CreateKind::File), &gone));
    assert_eq!(f.ready(), vec![]);
}

#[test]
fn modified_maps_from_every_shape_a_backend_reports() {
    let shapes = [
        EventKind::Modify(ModifyKind::Data(DataChange::Any)),
        EventKind::Modify(ModifyKind::Metadata(MetadataKind::Any)),
        EventKind::Modify(ModifyKind::Any),
        EventKind::Access(AccessKind::Close(AccessMode::Write)),
        EventKind::Any,
    ];
    for shape in shapes {
        let mut f = Fx::new();
        let photo = f.path("a.jpg");
        put(&photo);
        f.feed(ev(shape, &photo));
        assert_eq!(
            f.ready(),
            vec![WatchKind::Modified { path: photo }],
            "{shape:?}"
        );
    }
}

#[test]
fn a_read_is_not_a_change() {
    let mut f = Fx::new();
    let photo = f.path("a.jpg");
    put(&photo);
    f.feed(ev(EventKind::Access(AccessKind::Read), &photo));
    f.feed(ev(
        EventKind::Access(AccessKind::Close(AccessMode::Read)),
        &photo,
    ));
    f.feed(ev(EventKind::Other, &photo));
    assert_eq!(f.ready(), vec![]);
}

#[test]
fn adjacent_modifies_of_one_file_are_one_event() {
    let mut f = Fx::new();
    let photo = f.path("a.jpg");
    put(&photo);
    let change = EventKind::Modify(ModifyKind::Data(DataChange::Any));
    f.feed(ev(change, &photo));
    f.feed(ev(change, &photo));
    assert_eq!(f.ready(), vec![WatchKind::Modified { path: photo }]);
}

#[test]
fn a_directory_change_is_not_a_modified() {
    let mut f = Fx::new();
    let dir = f.path("shoot");
    std::fs::create_dir(&dir).unwrap();
    f.feed(ev(EventKind::Modify(ModifyKind::Any), &dir));
    assert_eq!(f.ready(), vec![]);
}

#[test]
fn removed_maps_when_the_path_is_gone() {
    for shape in [RemoveKind::File, RemoveKind::Any, RemoveKind::Other] {
        let mut f = Fx::new();
        let gone = f.path("a.jpg");
        f.feed(ev(EventKind::Remove(shape), &gone));
        assert_eq!(f.ready(), vec![WatchKind::Removed { path: gone }]);
    }
}

#[test]
fn removed_for_a_file_that_came_back_is_modified() {
    // FSEvents flags stick to a path: a recreated file can report a remove.
    let mut f = Fx::new();
    let photo = f.path("a.jpg");
    put(&photo);
    f.feed(ev(EventKind::Remove(RemoveKind::File), &photo));
    assert_eq!(f.ready(), vec![WatchKind::Modified { path: photo }]);
}

#[test]
fn any_kind_with_no_file_is_a_removal() {
    let mut f = Fx::new();
    let gone = f.path("a.jpg");
    f.feed(ev(EventKind::Any, &gone));
    assert_eq!(f.ready(), vec![WatchKind::Removed { path: gone }]);
}

// --- Renames, by backend shape ---

#[test]
fn inotify_rename_pairs_on_the_tracker_and_its_both_is_not_a_second_event() {
    let mut f = Fx::new();
    let (from, to) = (f.path("old.jpg"), f.path("sub/new.jpg"));
    put(&to);
    f.feed(ev(name(RenameMode::From), &from).set_tracker(7));
    f.feed(ev(name(RenameMode::To), &to).set_tracker(7));
    f.feed(
        Event::new(name(RenameMode::Both))
            .add_path(from.clone())
            .add_path(to.clone())
            .set_tracker(7),
    );
    assert_eq!(f.after_window(), vec![WatchKind::Renamed { from, to }]);
}

#[test]
fn inotify_interleaved_renames_pair_by_tracker_not_by_order() {
    let mut f = Fx::new();
    let (a, b, c, d) = (
        f.path("a.jpg"),
        f.path("b.jpg"),
        f.path("c.jpg"),
        f.path("d.jpg"),
    );
    put(&c);
    put(&d);
    f.feed(ev(name(RenameMode::From), &a).set_tracker(1));
    f.feed(ev(name(RenameMode::From), &b).set_tracker(2));
    f.feed(ev(name(RenameMode::To), &d).set_tracker(2));
    f.feed(ev(name(RenameMode::To), &c).set_tracker(1));
    assert_eq!(
        f.after_window(),
        vec![
            WatchKind::Renamed { from: a, to: c },
            WatchKind::Renamed { from: b, to: d },
        ]
    );
}

#[test]
fn a_both_with_no_to_before_it_is_a_rename() {
    let mut f = Fx::new();
    let (from, to) = (f.path("old.jpg"), f.path("new.jpg"));
    put(&to);
    f.feed(
        Event::new(name(RenameMode::Both))
            .add_path(from.clone())
            .add_path(to.clone()),
    );
    assert_eq!(f.ready(), vec![WatchKind::Renamed { from, to }]);
}

#[test]
fn windows_rename_pairs_with_no_tracker() {
    let mut f = Fx::new();
    let (from, to) = (f.path("old.jpg"), f.path("new.jpg"));
    put(&to);
    f.feed(ev(name(RenameMode::From), &from));
    f.feed(ev(name(RenameMode::To), &to));
    assert_eq!(f.ready(), vec![WatchKind::Renamed { from, to }]);
}

#[test]
fn fsevents_rename_pairs_by_what_the_disk_says_in_either_order() {
    let mut f = Fx::new();
    let (from, to) = (f.path("old.jpg"), f.path("new.jpg"));
    put(&to);
    f.feed(ev(name(RenameMode::Any), &from));
    f.feed(ev(name(RenameMode::Any), &to));
    assert_eq!(
        f.ready(),
        vec![WatchKind::Renamed {
            from: from.clone(),
            to: to.clone()
        }]
    );

    f.feed(ev(name(RenameMode::Any), &to));
    f.feed(ev(name(RenameMode::Any), &from));
    assert_eq!(f.ready(), vec![WatchKind::Renamed { from, to }]);
}

#[test]
fn fsevents_sticky_create_on_a_renamed_file_does_not_collide_with_the_rename() {
    // A file created and renamed at once reports Create then Any on each path.
    let mut f = Fx::new();
    let (from, to) = (f.path("old.jpg"), f.path("new.jpg"));
    put(&to);
    f.feed(ev(EventKind::Create(CreateKind::File), &from));
    f.feed(ev(name(RenameMode::Any), &from));
    f.feed(ev(EventKind::Create(CreateKind::File), &to));
    f.feed(ev(name(RenameMode::Any), &to));
    assert_eq!(f.after_window(), vec![WatchKind::Renamed { from, to }]);
}

#[test]
fn unpaired_source_becomes_renamed_from_and_a_removal() {
    for tracker in [Some(3), None] {
        let mut f = Fx::new();
        let from = f.path("old.jpg");
        let mut event = ev(name(RenameMode::From), &from);
        if let Some(t) = tracker {
            event = event.set_tracker(t);
        }
        f.feed(event);
        assert_eq!(f.ready(), vec![], "held for its window");
        let out = f.after_window();
        assert_eq!(out, vec![WatchKind::RenamedFrom { path: from.clone() }]);
        assert_eq!(out[0].action(), WatchAction::MarkMissing { path: from });
    }
}

#[test]
fn unpaired_destination_becomes_renamed_to_and_a_creation() {
    for tracker in [Some(3), None] {
        let mut f = Fx::new();
        let to = f.path("new.jpg");
        put(&to);
        let mut event = ev(name(RenameMode::To), &to);
        if let Some(t) = tracker {
            event = event.set_tracker(t);
        }
        f.feed(event);
        let out = f.ready();
        assert_eq!(out, vec![WatchKind::RenamedTo { path: to.clone() }]);
        assert_eq!(out[0].action(), WatchAction::Upsert { path: to });
    }
}

#[test]
fn fsevents_unpaired_halves_expire_to_their_own_kinds() {
    let mut f = Fx::new();
    let gone = f.path("gone.jpg");
    f.feed(ev(name(RenameMode::Any), &gone));
    assert_eq!(f.ready(), vec![]);
    assert_eq!(
        f.after_window(),
        vec![WatchKind::RenamedFrom { path: gone }]
    );

    let here = f.path("here.jpg");
    put(&here);
    f.feed(ev(name(RenameMode::Any), &here));
    assert_eq!(f.ready(), vec![]);
    assert_eq!(f.after_window(), vec![WatchKind::RenamedTo { path: here }]);
}

#[test]
fn untracked_halves_with_nothing_in_common_are_never_paired() {
    // One photo leaving and an unrelated one arriving must not swap identities.
    let mut f = Fx::new();
    let gone = f.path("a/one.jpg");
    let here = f.path("b/two.jpg");
    put(&here);
    f.feed(ev(name(RenameMode::Any), &gone));
    f.feed(ev(name(RenameMode::Any), &here));
    assert_eq!(
        f.after_window(),
        vec![
            WatchKind::RenamedFrom { path: gone },
            WatchKind::RenamedTo { path: here },
        ]
    );
}

#[test]
fn a_move_keeping_the_name_pairs_across_directories_with_no_tracker() {
    let mut f = Fx::new();
    let (from, to) = (f.path("a/one.jpg"), f.path("b/one.jpg"));
    put(&to);
    f.feed(ev(name(RenameMode::Any), &from));
    f.feed(ev(name(RenameMode::Any), &to));
    assert_eq!(f.ready(), vec![WatchKind::Renamed { from, to }]);
}

#[test]
fn a_held_half_keeps_its_place_in_the_order() {
    let mut f = Fx::new();
    let from = f.path("old.jpg");
    let other = f.path("other.jpg");
    put(&other);
    f.feed(ev(name(RenameMode::From), &from));
    f.feed(ev(EventKind::Create(CreateKind::File), &other));
    assert_eq!(f.ready(), vec![], "nothing overtakes the held half");
    assert_eq!(
        f.after_window(),
        vec![
            WatchKind::RenamedFrom { path: from },
            WatchKind::Created { path: other },
        ]
    );
}

#[test]
fn a_rename_to_a_name_a_scan_would_refuse_is_the_old_path_going_away() {
    let mut f = Fx::new();
    let (from, to) = (f.path("a.jpg"), f.path("a.txt"));
    std::fs::write(&to, "words").unwrap();
    f.feed(ev(name(RenameMode::From), &from));
    f.feed(ev(name(RenameMode::To), &to));
    assert_eq!(f.ready(), vec![WatchKind::RenamedFrom { path: from }]);
}

#[test]
fn publish_from_staging_is_one_rename_to() {
    // The import's publish step: From the staging name, To the photo, then Both.
    let mut f = Fx::new();
    let staging = f.path(&staging_name(ShootId::from_bytes([1; 8]), 0));
    let photo = f.path("IMG_0001.jpg");
    put(&photo);
    f.feed(ev(name(RenameMode::From), &staging).set_tracker(9));
    f.feed(ev(name(RenameMode::To), &photo).set_tracker(9));
    f.feed(
        Event::new(name(RenameMode::Both))
            .add_path(staging)
            .add_path(photo.clone())
            .set_tracker(9),
    );
    assert_eq!(f.after_window(), vec![WatchKind::RenamedTo { path: photo }]);
}

#[test]
fn a_rename_into_an_excluded_directory_is_the_old_path_going_away() {
    let mut f = Fx::new();
    let (from, to) = (f.path("a.jpg"), f.path("#tmp/a.jpg"));
    put(&to);
    f.feed(
        Event::new(name(RenameMode::Both))
            .add_path(from.clone())
            .add_path(to),
    );
    assert_eq!(f.ready(), vec![WatchKind::RenamedFrom { path: from }]);
}

// --- Directories ---

#[test]
fn a_directory_arriving_whole_reports_each_file_inside_it() {
    let mut f = Fx::new();
    let dir = f.path("shoot");
    let (a, b) = (dir.join("a.jpg"), dir.join("sub/b.jpg"));
    put(&a);
    put(&b);
    put(&dir.join("#tmp/skip.jpg"));
    std::fs::write(dir.join("notes.txt"), "words").unwrap();
    f.feed(ev(EventKind::Create(CreateKind::Folder), &dir));
    let mut out = f.ready();
    out.sort_by_key(|k| format!("{k:?}"));
    assert_eq!(
        out,
        vec![
            WatchKind::Created { path: a },
            WatchKind::Created { path: b },
        ]
    );
}

#[test]
fn an_unpaired_directory_destination_also_reports_each_file() {
    let mut f = Fx::new();
    let dir = f.path("shoot");
    let a = dir.join("a.jpg");
    put(&a);
    f.feed(ev(name(RenameMode::To), &dir));
    assert_eq!(f.ready(), vec![WatchKind::Created { path: a }]);
}

#[test]
fn a_directory_rename_is_one_rename_that_moves_every_row_under_it() {
    let mut f = Fx::new();
    let (from, to) = (f.path("old"), f.path("new"));
    put(&to.join("a.jpg"));
    f.feed(ev(name(RenameMode::From), &from));
    f.feed(ev(name(RenameMode::To), &to));
    assert_eq!(
        f.ready(),
        vec![WatchKind::Renamed {
            from: from.clone(),
            to: to.clone()
        }]
    );

    let mut index = CatalogIndex::open(f.base.0.join("db/catalog.db")).unwrap();
    index.upsert(&photo(&from.join("a.jpg"))).unwrap();
    assert_eq!(
        apply_rename(&mut index, &from, &to).unwrap(),
        RenameApplied::Directory { rows: 1 }
    );
    assert_eq!(index.count().unwrap(), 1);
    assert!(!index
        .move_path(from.join("a.jpg"), to.join("b.jpg"))
        .unwrap());
}

fn photo(path: &Path) -> ScannedPhoto {
    ScannedPhoto {
        path: path.to_path_buf(),
        size: 1,
        modified: None,
        extension: "jpg".into(),
    }
}

#[test]
fn apply_rename_reports_each_result() {
    let base = tempdir();
    let mut index = CatalogIndex::open(base.0.join("catalog.db")).unwrap();
    let (a, b, c) = (
        base.0.join("a.jpg"),
        base.0.join("b.jpg"),
        base.0.join("c.jpg"),
    );
    index.upsert(&photo(&a)).unwrap();
    index.upsert(&photo(&c)).unwrap();
    assert_eq!(
        apply_rename(&mut index, &a, &b).unwrap(),
        RenameApplied::File
    );
    assert_eq!(
        apply_rename(&mut index, &a, &b).unwrap(),
        RenameApplied::NotIndexed
    );
    assert!(matches!(
        apply_rename(&mut index, &b, &c),
        Err(CatalogError::PathAlreadyIndexed { .. })
    ));
}

// --- Overflow ---

#[test]
fn a_rescan_flag_from_a_backend_is_overflow() {
    let mut f = Fx::new();
    f.feed(Event::new(EventKind::Other).set_flag(Flag::Rescan));
    assert_eq!(f.ready(), vec![WatchKind::Overflow]);
}

#[test]
fn a_rescan_flag_wins_over_any_paths_on_the_event() {
    let mut f = Fx::new();
    let photo = f.path("a.jpg");
    put(&photo);
    f.feed(ev(EventKind::Create(CreateKind::File), &photo).set_flag(Flag::Rescan));
    assert_eq!(f.ready(), vec![WatchKind::Overflow]);
}

#[test]
fn an_error_from_the_watcher_is_overflow_while_the_root_is_there() {
    let mut f = Fx::new();
    f.t.feed(Err(notify::Error::generic("stream failed")), f.now);
    assert_eq!(f.ready(), vec![WatchKind::Overflow]);
}

#[test]
fn an_error_from_the_watcher_with_the_root_gone_is_root_lost_only() {
    let mut f = Fx::new();
    std::fs::remove_file(f.path(".fotella-root")).unwrap();
    f.t.feed(Err(notify::Error::generic("stream failed")), f.now);
    assert_eq!(f.ready(), vec![WatchKind::RootLost]);
}

#[test]
fn a_full_raw_queue_is_detected_and_becomes_overflow() {
    let (sink, source) = raw_queue(1);
    assert!(!source.take_lost());
    sink.push(Ok(Event::new(EventKind::Other)));
    assert!(!source.take_lost(), "the first report fits");
    sink.push(Ok(Event::new(EventKind::Other)));
    assert!(source.take_lost(), "the second is detected as lost");
    assert!(!source.take_lost(), "and reported once");

    let mut f = Fx::new();
    f.t.overflowed();
    assert_eq!(f.ready(), vec![WatchKind::Overflow]);
}

#[test]
fn adjacent_undelivered_overflows_are_one_but_a_delivered_one_is_not_merged() {
    let mut f = Fx::new();
    f.t.overflowed();
    f.t.overflowed();
    assert_eq!(f.ready(), vec![WatchKind::Overflow]);
    f.t.overflowed();
    assert_eq!(f.ready(), vec![WatchKind::Overflow]);
}

#[test]
fn a_directory_too_big_to_walk_is_overflow_not_a_partial_answer() {
    let mut f = Fx::new();
    let dir = f.path("shoot");
    put(&dir.join("a.jpg"));
    put(&dir.join("b.jpg"));
    f.t.set_expand_bound(1);
    f.feed(ev(EventKind::Create(CreateKind::Folder), &dir));
    assert_eq!(f.ready(), vec![WatchKind::Overflow]);
}

#[test]
fn the_scan_bound_in_the_options_does_not_limit_a_directory_walk() {
    let mut options = ScanOptions::library_default();
    options.max_entries = Some(1);
    let mut f = Fx::with_options(options);
    let dir = f.path("shoot");
    let (a, b) = (dir.join("a.jpg"), dir.join("b.jpg"));
    put(&a);
    put(&b);
    f.feed(ev(EventKind::Create(CreateKind::Folder), &dir));
    assert_eq!(f.ready().len(), 2);
}

#[cfg(unix)]
#[test]
fn a_directory_that_cannot_be_read_whole_is_overflow() {
    use std::os::unix::fs::PermissionsExt;
    let mut f = Fx::new();
    let dir = f.path("shoot");
    put(&dir.join("a.jpg"));
    let locked = dir.join("locked");
    std::fs::create_dir(&locked).unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    f.feed(ev(EventKind::Create(CreateKind::Folder), &dir));
    let out = f.ready();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(out, vec![WatchKind::Overflow]);
}

#[test]
fn overflow_leads_to_a_bounded_rescan_of_that_root_only() {
    let base = tempdir();
    let db = base.0.join("catalog.db");
    let mut index = CatalogIndex::open(&db).unwrap();
    let mut library = Library::beside(&db).unwrap();
    let (one, two) = (base.0.join("one"), base.0.join("two"));
    std::fs::create_dir_all(&one).unwrap();
    std::fs::create_dir_all(&two).unwrap();
    let AddOutcome::Added(first) = library.add_root(&one, &mut index).unwrap() else {
        panic!();
    };
    library.add_root(&two, &mut index).unwrap();

    // Both files arrive with no event: exactly what a loss looks like.
    put(&one.join("lost.jpg"));
    put(&two.join("other.jpg"));

    let mut t = Translator::new(
        &first,
        ScanOptions::library_default(),
        Arc::new(FakeVolumes::default()),
    );
    let now = Instant::now();
    t.feed(Ok(Event::new(EventKind::Other).set_flag(Flag::Rescan)), now);
    let out = t.take_ready(now);
    assert_eq!(out, vec![WatchKind::Overflow]);
    assert_eq!(out[0].action(), WatchAction::RescanRoot);

    let report = library
        .rescan_root(
            &first.id,
            &mut index,
            ScanOptions::library_default(),
            |_| {},
        )
        .unwrap();
    assert_eq!(report.roots.len(), 1, "that root and no other");
    let RootScanResult::Scanned { end, .. } = &report.roots[0].result else {
        panic!("{:?}", report.roots[0].result);
    };
    assert_eq!(end.stop, ScanStop::Complete);
    assert_eq!(end.photos, 1);
    assert_eq!(index.count().unwrap(), 1, "the other root was not walked");

    // The bound holds: a rescan that reaches it stops, truncated.
    let mut tight = ScanOptions::library_default();
    tight.max_entries = Some(1);
    put(&one.join("second.jpg"));
    let report = library
        .rescan_root(&first.id, &mut index, tight, |_| {})
        .unwrap();
    let RootScanResult::Scanned { end, .. } = &report.roots[0].result else {
        panic!("{:?}", report.roots[0].result);
    };
    assert_eq!(end.stop, ScanStop::Truncated);
}

#[test]
fn a_rescan_of_a_root_that_is_not_in_the_library_is_refused() {
    let base = tempdir();
    let db = base.0.join("catalog.db");
    let mut index = CatalogIndex::open(&db).unwrap();
    let library = Library::beside(&db).unwrap();
    let stranger = fotella_catalog::RootId::parse("fr-0123456789abcdef").unwrap();
    assert!(matches!(
        library.rescan_root(
            &stranger,
            &mut index,
            ScanOptions::library_default(),
            |_| {}
        ),
        Err(LibraryError::RootNotFound)
    ));
    assert!(matches!(
        library.spawn_rescan_root(&stranger, &db, ScanOptions::library_default()),
        Err(LibraryError::RootNotFound)
    ));
}

#[test]
fn a_spawned_rescan_finds_what_was_lost() {
    let base = tempdir();
    let db = base.0.join("catalog.db");
    let mut index = CatalogIndex::open(&db).unwrap();
    let mut library = Library::beside(&db).unwrap();
    let one = base.0.join("one");
    std::fs::create_dir_all(&one).unwrap();
    let AddOutcome::Added(root) = library.add_root(&one, &mut index).unwrap() else {
        panic!();
    };
    put(&one.join("lost.jpg"));
    let report = library
        .spawn_rescan_root(&root.id, &db, ScanOptions::library_default())
        .unwrap()
        .join()
        .unwrap();
    assert!(matches!(
        report.roots[0].result,
        RootScanResult::Scanned { .. }
    ));
    assert_eq!(index.count().unwrap(), 1);
}

// --- Root loss and return ---

#[test]
fn a_marker_removed_is_root_lost_at_once_and_its_own_event_is_not_emitted() {
    let mut f = Fx::new();
    let marker = f.path(".fotella-root");
    std::fs::remove_file(&marker).unwrap();
    f.feed(ev(EventKind::Remove(RemoveKind::File), &marker));
    assert_eq!(f.ready(), vec![WatchKind::RootLost]);
    assert!(f.t.is_lost());
}

#[test]
fn the_root_directory_going_away_is_root_lost() {
    // FSEvents reports this as a From with the root's own path.
    let mut f = Fx::new();
    let root = f.root.path.clone();
    let moved = root.with_file_name("Moved");
    std::fs::rename(&root, &moved).unwrap();
    f.feed(ev(name(RenameMode::From), &root));
    assert_eq!(f.after_window(), vec![WatchKind::RootLost]);
}

#[test]
fn the_probe_notices_a_loss_no_event_reported() {
    let mut f = Fx::new();
    std::fs::remove_file(f.path(".fotella-root")).unwrap();
    assert_eq!(f.probe(), None);
    assert_eq!(f.ready(), vec![WatchKind::RootLost]);
}

#[test]
fn a_probe_of_a_healthy_root_says_nothing() {
    let mut f = Fx::new();
    assert_eq!(f.probe(), None);
    assert_eq!(f.ready(), vec![]);
}

#[test]
fn another_roots_marker_at_this_path_is_a_loss() {
    let mut f = Fx::new();
    std::fs::write(
        f.path(".fotella-root"),
        "fotella-root v1\nfr-0000000000000000\n",
    )
    .unwrap();
    assert_eq!(f.probe(), None);
    assert_eq!(f.ready(), vec![WatchKind::RootLost]);
}

#[test]
fn root_lost_is_emitted_once_and_events_for_a_lost_root_are_dropped() {
    let mut f = Fx::new();
    let photo = f.path("a.jpg");
    put(&photo);
    std::fs::remove_file(f.path(".fotella-root")).unwrap();
    f.probe();
    assert_eq!(f.ready(), vec![WatchKind::RootLost]);

    f.feed(ev(EventKind::Create(CreateKind::File), &photo));
    f.feed(Event::new(EventKind::Other).set_flag(Flag::Rescan));
    f.t.overflowed();
    f.t.feed(Err(notify::Error::generic("stream failed")), f.now);
    f.probe();
    assert_eq!(f.after_window(), vec![]);
}

#[test]
fn a_lost_root_drops_what_it_was_holding() {
    let mut f = Fx::new();
    let from = f.path("old.jpg");
    f.feed(ev(name(RenameMode::From), &from));
    std::fs::remove_file(f.path(".fotella-root")).unwrap();
    f.probe();
    assert_eq!(f.after_window(), vec![WatchKind::RootLost]);
}

#[test]
fn root_lost_then_found_at_a_new_path_re_reads_identity_and_rescans() {
    let mut f = Fx::new();
    let db = f.base.0.join("db/catalog.db");
    let mut index = CatalogIndex::open(&db).unwrap();
    let mut library = Library::beside(&db).unwrap();
    let old = f.root.path.clone();
    put(&old.join("a.jpg"));
    let scan = library
        .scan_blocking(&mut index, ScanOptions::library_default(), |_| {})
        .unwrap();
    assert!(matches!(
        scan.roots[0].result,
        RootScanResult::Scanned { .. }
    ));

    // The remount: `Card` comes back as `Card 1`, with the same marker.
    let new_card = f.base.0.join("volumes").join("Card 1");
    std::fs::rename(old.parent().unwrap(), &new_card).unwrap();
    let new = new_card.join("Photos");
    assert_eq!(f.probe(), None, "this probe finds it lost");
    assert_eq!(f.ready(), vec![WatchKind::RootLost]);

    // Not findable until the source lists the volume.
    assert_eq!(f.probe(), None);
    *f.volumes.volumes.lock().unwrap() = vec![new_card.clone()];
    let located = f.probe().expect("located on the mounted volume");
    assert_eq!(located, new);
    assert_eq!(f.ready(), vec![], "nothing until the watcher is armed");

    f.t.armed(located);
    let out = f.ready();
    assert_eq!(out, vec![WatchKind::RootFound { path: new.clone() }]);
    assert_eq!(
        out[0].action(),
        WatchAction::ReidentifyThenRescan { path: new.clone() }
    );
    assert!(!f.t.is_lost());

    // The consumer's section 8: the same token at a new path rebases the rows.
    let AddOutcome::Relocated { root, from } = library.add_root(&new, &mut index).unwrap() else {
        panic!("relocated");
    };
    assert_eq!(from, old);
    assert_eq!(root.id, f.root.id);
    library
        .rescan_root(&root.id, &mut index, ScanOptions::library_default(), |_| {})
        .unwrap();
    assert_eq!(index.count().unwrap(), 1);
    assert!(index
        .move_path(new.join("a.jpg"), new.join("b.jpg"))
        .unwrap());

    // Events flow again, at the new path.
    let later = new.join("later.jpg");
    put(&later);
    f.feed(ev(EventKind::Create(CreateKind::File), &later));
    assert_eq!(f.ready(), vec![WatchKind::Created { path: later }]);
}

#[test]
fn root_found_at_the_same_path_when_the_marker_returns() {
    let mut f = Fx::new();
    let marker = f.path(".fotella-root");
    let contents = std::fs::read(&marker).unwrap();
    std::fs::remove_file(&marker).unwrap();
    assert_eq!(f.probe(), None);
    assert_eq!(f.ready(), vec![WatchKind::RootLost]);

    std::fs::write(&marker, contents).unwrap();
    let located = f.probe().expect("the marker is back");
    assert_eq!(located, f.root.path);
    f.t.armed(located);
    assert_eq!(
        f.ready(),
        vec![WatchKind::RootFound {
            path: f.root.path.clone()
        }]
    );
}

#[test]
fn root_found_at_a_sibling_after_a_folder_rename() {
    let mut f = Fx::new();
    let old = f.root.path.clone();
    let new = old.with_file_name("Renamed");
    std::fs::rename(&old, &new).unwrap();
    f.probe();
    assert_eq!(f.ready(), vec![WatchKind::RootLost]);
    assert_eq!(f.probe(), Some(new));
}

#[test]
fn a_root_found_in_two_places_stays_lost_until_the_user_picks() {
    let mut f = Fx::new();
    let old = f.root.path.clone();
    let contents = std::fs::read(old.join(".fotella-root")).unwrap();
    for name in ["CloneA", "CloneB"] {
        let clone = old.with_file_name(name);
        std::fs::create_dir(&clone).unwrap();
        std::fs::write(clone.join(".fotella-root"), &contents).unwrap();
    }
    std::fs::remove_file(old.join(".fotella-root")).unwrap();
    f.probe();
    assert_eq!(f.ready(), vec![WatchKind::RootLost]);
    assert_eq!(f.probe(), None);
    assert_eq!(f.ready(), vec![]);
    assert!(f.t.is_lost());
}

#[test]
fn a_mount_table_that_cannot_be_read_leaves_the_root_lost_without_failing() {
    let mut f = Fx::new();
    *f.volumes.fail.lock().unwrap() = true;
    std::fs::remove_file(f.path(".fotella-root")).unwrap();
    f.probe();
    assert_eq!(f.ready(), vec![WatchKind::RootLost]);
    assert_eq!(f.probe(), None);
}

#[test]
fn a_watcher_that_will_not_start_reports_root_lost_and_retries() {
    let mut f = Fx::new();
    f.t.arm_failed();
    assert_eq!(f.ready(), vec![WatchKind::RootLost]);
    let again = f.probe().expect("the root is there, so try again");
    f.t.armed(again.clone());
    assert_eq!(f.ready(), vec![WatchKind::RootFound { path: again }]);
}

// --- Actions ---

#[test]
fn every_kind_has_its_contract_action() {
    let p = PathBuf::from("/r/a.jpg");
    let q = PathBuf::from("/r/b.jpg");
    let rows = [
        (
            WatchKind::Created { path: p.clone() },
            WatchAction::Upsert { path: p.clone() },
        ),
        (
            WatchKind::Modified { path: p.clone() },
            WatchAction::Refresh { path: p.clone() },
        ),
        (
            WatchKind::Removed { path: p.clone() },
            WatchAction::MarkMissing { path: p.clone() },
        ),
        (
            WatchKind::Renamed {
                from: p.clone(),
                to: q.clone(),
            },
            WatchAction::Move {
                from: p.clone(),
                to: q.clone(),
            },
        ),
        (
            WatchKind::RenamedFrom { path: p.clone() },
            WatchAction::MarkMissing { path: p.clone() },
        ),
        (
            WatchKind::RenamedTo { path: p.clone() },
            WatchAction::Upsert { path: p.clone() },
        ),
        (WatchKind::Overflow, WatchAction::RescanRoot),
        (WatchKind::RootLost, WatchAction::HoldRoot),
        (
            WatchKind::RootFound { path: p.clone() },
            WatchAction::ReidentifyThenRescan { path: p.clone() },
        ),
    ];
    assert_eq!(rows.len(), 9, "the nine kinds, and nothing else");
    for (kind, action) in rows {
        assert_eq!(kind.action(), action);
    }
}

// --- Ignored names ---

#[test]
fn every_ignored_name_class_is_refused_by_the_predicate() {
    let staging = staging_name(ShootId::from_bytes([1; 8]), 3);
    for name in [
        staging.as_str(),
        ".fotella.ini.123-4.tmp",
        ".fotella-root",
        "fotella-library.roots",
        ".fotella-library.roots.123-4.tmp",
        "index-abc.sqlite",
        "index-abc.sqlite-wal",
        "index-abc.sqlite-shm",
        "index-abc.sqlite-journal",
    ] {
        assert!(is_watch_ignored(name), "{name}");
    }
    for name in [
        "a.jpg",
        ".fotella.ini",
        ".fotella-import-x.part",
        "keep.txt.1-1.tmp",
        ".fotella-rootless",
    ] {
        assert!(!is_watch_ignored(name), "{name}");
    }
}

#[test]
fn no_event_is_emitted_for_any_ignored_name_even_holding_jpeg_bytes() {
    let staging = staging_name(ShootId::from_bytes([1; 8]), 0);
    for name in [
        staging.as_str(),
        ".fotella.ini.1-1.tmp",
        "fotella-library.roots",
        ".fotella-library.roots.1-1.tmp",
        "index.sqlite",
        "index.sqlite-wal",
    ] {
        let mut f = Fx::new();
        let path = f.path(name);
        put(&path);
        for kind in [
            EventKind::Create(CreateKind::File),
            EventKind::Modify(ModifyKind::Any),
            EventKind::Remove(RemoveKind::File),
            name_any(),
        ] {
            f.feed(ev(kind, &path));
        }
        f.feed(ev(name_from(), &path));
        f.feed(ev(name_to(), &path));
        assert_eq!(f.after_window(), vec![], "{name}");
    }
}

fn name_any() -> EventKind {
    name(RenameMode::Any)
}

fn name_from() -> EventKind {
    name(RenameMode::From)
}

fn name_to() -> EventKind {
    name(RenameMode::To)
}

#[test]
fn the_marker_itself_is_never_emitted_while_it_stays_good() {
    let mut f = Fx::new();
    let marker = f.path(".fotella-root");
    f.feed(ev(EventKind::Modify(ModifyKind::Any), &marker));
    f.feed(ev(EventKind::Create(CreateKind::File), &marker));
    assert_eq!(f.ready(), vec![]);
    assert!(!f.t.is_lost());
}

#[test]
fn nothing_inside_an_excluded_directory_is_emitted() {
    for dir in ["#tmp", "#CACHE", ".git"] {
        let mut f = Fx::new();
        let photo = f.path(dir).join("deep").join("a.jpg");
        put(&photo);
        f.feed(ev(EventKind::Create(CreateKind::File), &photo));
        f.feed(ev(EventKind::Create(CreateKind::Folder), &f.path(dir)));
        assert_eq!(f.ready(), vec![], "{dir}");
    }
}

#[test]
fn an_exclusion_added_to_the_options_applies() {
    let mut f = Fx::with_options(ScanOptions::library_default().exclude("Private"));
    let photo = f.path("Private/a.jpg");
    put(&photo);
    f.feed(ev(EventKind::Create(CreateKind::File), &photo));
    assert_eq!(f.ready(), vec![]);
}

#[test]
fn nothing_inside_an_export_directory_is_emitted() {
    let mut f = Fx::new();
    let export = f.path("out");
    std::fs::create_dir(&export).unwrap();
    std::fs::write(export.join(".fotella-exports"), "fotella-exports v1\n").unwrap();
    let photo = export.join("sub/a.jpg");
    put(&photo);
    f.feed(ev(EventKind::Create(CreateKind::File), &photo));
    f.feed(ev(EventKind::Create(CreateKind::Folder), &export));
    assert_eq!(f.ready(), vec![]);
}

#[test]
fn a_directory_merely_named_like_an_export_is_still_watched() {
    let mut f = Fx::new();
    let photo = f.path("fotella-exports/a.jpg");
    put(&photo);
    f.feed(ev(EventKind::Create(CreateKind::File), &photo));
    assert_eq!(f.ready(), vec![WatchKind::Created { path: photo }]);
}

#[test]
fn nothing_inside_a_nested_root_is_emitted() {
    let mut f = Fx::new();
    let nested = f.path("nested");
    std::fs::create_dir(&nested).unwrap();
    std::fs::write(
        nested.join(".fotella-root"),
        "fotella-root v1\nfr-0000000000000000\n",
    )
    .unwrap();
    let photo = nested.join("a.jpg");
    put(&photo);
    f.feed(ev(EventKind::Create(CreateKind::File), &photo));
    f.feed(ev(EventKind::Create(CreateKind::Folder), &nested));
    assert_eq!(f.ready(), vec![]);
}

#[test]
fn a_path_outside_the_root_or_the_root_itself_is_ignored() {
    let f = Fx::new();
    let options = ScanOptions::library_default();
    assert!(is_watch_ignored_path(
        &f.root.path,
        Path::new("/elsewhere/a.jpg"),
        &options
    ));
    assert!(is_watch_ignored_path(&f.root.path, &f.root.path, &options));
    assert!(!is_watch_ignored_path(
        &f.root.path,
        &f.path("a.jpg"),
        &options
    ));
}

#[test]
fn a_file_named_like_an_excluded_directory_is_not_refused() {
    let f = Fx::new();
    let file = f.path("#tmp");
    put(&file);
    assert!(!is_watch_ignored_path(
        &f.root.path,
        &file,
        &ScanOptions::library_default()
    ));
}

// --- The running service ---

/// Starting a real watcher took 17 to 23 seconds per call from this test binary
/// on the machine this was written on (contract section 9.1), so this is not a
/// measure of the engine.
const REAL_DEADLINE: Duration = Duration::from_secs(180);

fn wait_for(
    service: &WatchService,
    what: &str,
    mut matches: impl FnMut(&WatchKind) -> bool,
) -> WatchKind {
    let deadline = Instant::now() + REAL_DEADLINE;
    while Instant::now() < deadline {
        if let Some(event) = service.recv_timeout(Duration::from_millis(100)) {
            if matches(&event.kind) {
                return event.kind;
            }
        }
    }
    panic!("no {what} within {REAL_DEADLINE:?}");
}

fn real_root() -> (TempDir, LibraryRoot) {
    let base = tempdir();
    let db = base.0.join("catalog.db");
    let mut index = CatalogIndex::open(&db).unwrap();
    let mut library = Library::beside(&db).unwrap();
    let dir = base.0.join("root");
    std::fs::create_dir_all(&dir).unwrap();
    let AddOutcome::Added(root) = library.add_root(&dir, &mut index).unwrap() else {
        panic!();
    };
    (base, root)
}

fn wait_for_state(service: &WatchService, root: &LibraryRoot, want: &RootWatchState) {
    let deadline = Instant::now() + REAL_DEADLINE;
    while Instant::now() < deadline {
        if service.state(&root.id).as_ref() == Some(want) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("never reached {want:?}: {:?}", service.state(&root.id));
}

#[test]
fn real_watcher_delivers_a_new_file_and_the_loss_and_return_of_the_root() {
    let (_base, root) = real_root();
    let mut service = WatchService::new(ScanOptions::library_default());
    service.start(root.clone()).unwrap();
    wait_for_state(&service, &root, &RootWatchState::Watching);
    // FSEvents can replay what just happened here; give it a moment to pass.
    std::thread::sleep(Duration::from_millis(300));

    let photo = root.path.join("a.jpg");
    put(&photo);
    wait_for(
        &service,
        "the new file",
        |k| matches!(k, WatchKind::Created { path } | WatchKind::Modified { path } if *path == photo),
    );

    let marker = root.path.join(".fotella-root");
    let contents = std::fs::read(&marker).unwrap();
    std::fs::remove_file(&marker).unwrap();
    wait_for(&service, "RootLost", |k| *k == WatchKind::RootLost);
    wait_for_state(&service, &root, &RootWatchState::Unavailable);

    std::fs::write(&marker, contents).unwrap();
    let found = wait_for(&service, "RootFound", |k| {
        matches!(k, WatchKind::RootFound { .. })
    });
    assert_eq!(
        found,
        WatchKind::RootFound {
            path: root.path.clone()
        }
    );
    wait_for_state(&service, &root, &RootWatchState::Watching);

    let second = root.path.join("b.jpg");
    put(&second);
    wait_for(
        &service,
        "a file after the return",
        |k| matches!(k, WatchKind::Created { path } | WatchKind::Modified { path } if *path == second),
    );
    assert!(service.stop(&root.id));
    assert!(!service.stop(&root.id));
    assert_eq!(service.state(&root.id), None);
}

#[test]
fn real_watcher_pairs_a_rename() {
    let (_base, root) = real_root();
    let photo = root.path.join("old.jpg");
    put(&photo);
    let mut service = WatchService::new(ScanOptions::library_default());
    service.start(root.clone()).unwrap();
    wait_for_state(&service, &root, &RootWatchState::Watching);
    std::thread::sleep(Duration::from_millis(300));

    let new = root.path.join("new.jpg");
    std::fs::rename(&photo, &new).unwrap();
    let got = wait_for(&service, "the rename", |k| {
        matches!(k, WatchKind::Renamed { .. })
    });
    assert_eq!(
        got,
        WatchKind::Renamed {
            from: photo,
            to: new
        }
    );
}

#[test]
fn a_root_unavailable_at_start_reports_root_lost_from_its_own_thread() {
    let root = LibraryRoot {
        id: fotella_catalog::RootId::parse("fr-0123456789abcdef").unwrap(),
        path: PathBuf::from("/nonexistent/fotella/root"),
    };
    let mut service = WatchService::with_source(
        ScanOptions::library_default(),
        Arc::new(FakeVolumes::default()),
    );
    service.start(root.clone()).unwrap();
    wait_for(&service, "RootLost", |k| *k == WatchKind::RootLost);
    wait_for_state(&service, &root, &RootWatchState::Unavailable);
}

#[test]
fn one_token_has_one_running_watch() {
    let (_base, root) = real_root();
    let mut service = WatchService::new(ScanOptions::library_default());
    service.start(root.clone()).unwrap();
    assert_eq!(
        service.start(root.clone()),
        Err(WatchError::AlreadyWatching)
    );
    assert!(service.stop(&root.id));
    service.start(root.clone()).unwrap();
}

// --- The device interface ---

fn direct(protocol: DirectProtocol) -> DirectDevice {
    DirectDevice {
        protocol,
        name: "Camera".into(),
    }
}

#[test]
fn a_direct_device_is_unsupported_and_that_is_not_an_error() {
    let interface = DeviceInterface::with_source(Arc::new(FakeVolumes::default()));
    for protocol in [DirectProtocol::Ptp, DirectProtocol::Mtp] {
        let device = direct(protocol);
        let answer = interface.discover(&Device::Direct(device.clone()));
        assert!(
            matches!(&answer, Ok(Discovery::Unsupported { device: d }) if *d == device),
            "{answer:?}"
        );
    }
}

#[test]
fn the_os_interface_gives_the_same_unsupported_result() {
    // This path runs unconditioned on all three platforms.
    let device = direct(DirectProtocol::Ptp);
    assert_eq!(
        DeviceInterface::new()
            .discover(&Device::Direct(device.clone()))
            .unwrap(),
        Discovery::Unsupported { device }
    );
}

#[test]
fn dcim_is_discovered_on_a_fake_mounted_volume() {
    let base = tempdir();
    let volume = base.0.join("Card");
    let dcim = volume.join("DCIM");
    for folder in ["100CANON", "101CANON", "Camera", ".thumbnails"] {
        std::fs::create_dir_all(dcim.join(folder)).unwrap();
    }
    std::fs::write(dcim.join("stray.jpg"), JPEG).unwrap();
    std::fs::create_dir_all(volume.join("MISC")).unwrap();

    let source = Arc::new(FakeVolumes::default());
    source.volumes.lock().unwrap().push(volume.clone());
    source
        .direct
        .lock()
        .unwrap()
        .push(direct(DirectProtocol::Mtp));
    let interface = DeviceInterface::with_source(source);

    let devices = interface.devices().unwrap();
    assert_eq!(
        devices,
        vec![
            Device::MountedVolume {
                path: volume.clone()
            },
            Device::Direct(direct(DirectProtocol::Mtp)),
        ]
    );
    assert_eq!(
        interface.discover(&devices[0]).unwrap(),
        Discovery::Dcim {
            volume,
            folders: vec![
                dcim.join("100CANON"),
                dcim.join("101CANON"),
                dcim.join("Camera")
            ],
            dcim,
        }
    );
    assert!(matches!(
        interface.discover(&devices[1]),
        Ok(Discovery::Unsupported { .. })
    ));
}

#[test]
fn dcim_is_matched_whatever_its_case() {
    let base = tempdir();
    let volume = base.0.join("Card");
    let dcim = volume.join("dcim");
    std::fs::create_dir_all(dcim.join("100CANON")).unwrap();
    let interface = DeviceInterface::with_source(Arc::new(FakeVolumes::default()));
    let answer = interface
        .discover(&Device::MountedVolume { path: volume })
        .unwrap();
    let Discovery::Dcim { dcim: found, .. } = answer else {
        panic!("{answer:?}");
    };
    assert_eq!(
        found.file_name().unwrap().to_ascii_lowercase(),
        std::ffi::OsStr::new("dcim")
    );
}

#[test]
fn an_empty_dcim_is_still_a_camera_folder() {
    let base = tempdir();
    let volume = base.0.join("Card");
    std::fs::create_dir_all(volume.join("DCIM")).unwrap();
    let interface = DeviceInterface::with_source(Arc::new(FakeVolumes::default()));
    let answer = interface
        .discover(&Device::MountedVolume {
            path: volume.clone(),
        })
        .unwrap();
    assert_eq!(
        answer,
        Discovery::Dcim {
            dcim: volume.join("DCIM"),
            volume,
            folders: vec![]
        }
    );
}

#[test]
fn a_volume_without_a_camera_folder_is_no_dcim() {
    let base = tempdir();
    let volume = base.0.join("Backup");
    std::fs::create_dir_all(volume.join("Documents")).unwrap();
    std::fs::write(volume.join("DCIM"), "a file, not a folder").unwrap();
    let interface = DeviceInterface::with_source(Arc::new(FakeVolumes::default()));
    assert_eq!(
        interface
            .discover(&Device::MountedVolume {
                path: volume.clone()
            })
            .unwrap(),
        Discovery::NoDcim { volume }
    );
}

#[test]
fn a_volume_that_went_away_is_a_real_error() {
    let interface = DeviceInterface::with_source(Arc::new(FakeVolumes::default()));
    let path = PathBuf::from("/nonexistent/fotella/volume");
    assert!(matches!(
        interface.discover(&Device::MountedVolume { path }),
        Err(DeviceError::VolumeUnavailable { .. })
    ));
}

#[test]
fn a_mount_table_that_cannot_be_read_is_a_real_error() {
    let source = Arc::new(FakeVolumes::default());
    *source.fail.lock().unwrap() = true;
    let interface = DeviceInterface::with_source(source);
    assert!(matches!(interface.devices(), Err(DeviceError::List { .. })));
}

#[test]
fn the_monitor_reports_devices_coming_and_going_and_a_bad_read_says_nothing() {
    let source = Arc::new(FakeVolumes::default());
    let (a, b) = (PathBuf::from("/fake/a"), PathBuf::from("/fake/b"));
    source.volumes.lock().unwrap().push(a.clone());
    let interface = DeviceInterface::with_source(Arc::clone(&source) as Arc<dyn VolumeSource>);
    let monitor = interface.monitor_every(Duration::from_millis(5));
    let next = || monitor.recv_timeout(Duration::from_secs(30)).unwrap();
    let mounted = |path: &Path| Device::MountedVolume {
        path: path.to_path_buf(),
    };

    assert_eq!(next(), DeviceEvent::Attached(mounted(&a)));

    source.volumes.lock().unwrap().push(b.clone());
    assert_eq!(next(), DeviceEvent::Attached(mounted(&b)));

    *source.fail.lock().unwrap() = true;
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(monitor.try_event(), None, "a failed read detaches nothing");
    *source.fail.lock().unwrap() = false;

    source.volumes.lock().unwrap().retain(|v| *v != a);
    assert_eq!(next(), DeviceEvent::Detached(mounted(&a)));

    source
        .direct
        .lock()
        .unwrap()
        .push(direct(DirectProtocol::Ptp));
    assert_eq!(
        next(),
        DeviceEvent::Attached(Device::Direct(direct(DirectProtocol::Ptp)))
    );
}
