//! A half-written export output (`.fotella-output-<job>-<seq>.part`) is invisible
//! to every admission path: `admit`, the watcher's admission, a scan, and the
//! watcher translator for Create, Modify and Remove. Literal names only.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use fotella_catalog::device::{DirectDevice, VolumeSource};
use fotella_catalog::watch::{watch_admits, Translator};
use fotella_catalog::{
    admit, AddOutcome, CatalogIndex, Library, LibraryRoot, ScanOptions, Scanner, WatchKind,
};
use notify::event::{CreateKind, DataChange, ModifyKind, RemoveKind};
use notify::{Event, EventKind};

const STAGE: &str = ".fotella-output-0123456789abcdef-00000001.part";
const CONTROL: &str = ".fotella-output-garbage.part";
const JPEG: &[u8] = b"\xff\xd8\xff\xe0\0\x10JFIF\0 padding padding padding";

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
        "fotella-outstage-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&path).unwrap();
    TempDir(std::fs::canonicalize(&path).unwrap())
}

struct NoVolumes;

impl VolumeSource for NoVolumes {
    fn mounted_volumes(&self) -> io::Result<Vec<PathBuf>> {
        Ok(Vec::new())
    }

    fn direct_devices(&self) -> io::Result<Vec<DirectDevice>> {
        Ok(Vec::new())
    }
}

fn root_and_translator() -> (TempDir, LibraryRoot, Translator) {
    let base = tempdir();
    let db = base.0.join("db");
    std::fs::create_dir_all(&db).unwrap();
    let mut index = CatalogIndex::open(db.join("catalog.db")).unwrap();
    let mut library = Library::beside(db.join("catalog.db")).unwrap();
    let dir = base.0.join("Photos");
    std::fs::create_dir_all(&dir).unwrap();
    let AddOutcome::Added(root) = library.add_root(&dir, &mut index).unwrap() else {
        panic!("a new root");
    };
    let t = Translator::new(
        &root,
        ScanOptions::library_default(),
        Arc::new(NoVolumes) as Arc<dyn VolumeSource>,
    );
    (base, root, t)
}

fn ev(kind: EventKind, path: &Path) -> Event {
    Event::new(kind).add_path(path.to_path_buf())
}

fn put(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, JPEG).unwrap();
    p
}

#[test]
fn admit_refuses_an_output_stage() {
    let d = tempdir();
    let p = put(&d.0, STAGE);
    assert!(admit(&p).is_none(), "admit took {STAGE}");
}

#[test]
fn watch_admits_refuses_an_output_stage() {
    let d = tempdir();
    let p = put(&d.0, STAGE);
    assert!(watch_admits(&p).is_none(), "watch_admits took {STAGE}");
}

#[test]
fn a_scan_returns_no_photo_for_an_output_stage() {
    let d = tempdir();
    put(&d.0, STAGE);
    let names: Vec<String> = Scanner::with_defaults()
        .scan(&d.0)
        .unwrap()
        .iter()
        .map(|p| p.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert!(!names.iter().any(|n| n == STAGE), "scan returned {names:?}");
}

#[test]
fn the_translator_emits_nothing_for_an_output_stage() {
    let (_base, root, mut t) = root_and_translator();
    let now = Instant::now();
    let stage = put(&root.path, STAGE);
    t.feed(Ok(ev(EventKind::Create(CreateKind::File), &stage)), now);
    t.feed(
        Ok(ev(
            EventKind::Modify(ModifyKind::Data(DataChange::Any)),
            &stage,
        )),
        now,
    );
    std::fs::remove_file(&stage).unwrap();
    t.feed(Ok(ev(EventKind::Remove(RemoveKind::File), &stage)), now);
    let got: Vec<WatchKind> = t.take_ready(now + fotella_catalog::RENAME_PAIR_WINDOW);
    assert_eq!(got, vec![], "events escaped for the stage path");
}

/// Control: a name that is not the exact stage grammar keeps today's behaviour.
/// Observed on the pre-fix tree: it is admitted (sniffed JPEG, so `jpg`).
#[test]
fn a_non_grammar_part_name_keeps_today_behaviour() {
    let d = tempdir();
    let p = put(&d.0, CONTROL);
    let a = admit(&p).expect("control is admitted today");
    assert_eq!(a.extension, "jpg");
}

// ---------------------------------------------------------------------------
// The real stage, seen from inside the publisher at every checkpoint.
// ---------------------------------------------------------------------------

use std::cell::{Cell, RefCell};

use fotella_catalog::{RootWatchState, WatchService};
use fotella_core::durable::{
    is_output_staging_name, publish_new_verified_with, PublishCheckpoint, PublishError,
    PublishHooks,
};
use fotella_core::{CancelToken, MemoryGovernor};

const ALL_CHECKPOINTS: [PublishCheckpoint; 7] = [
    PublishCheckpoint::Created,
    PublishCheckpoint::Written,
    PublishCheckpoint::Flushed,
    PublishCheckpoint::Verified,
    PublishCheckpoint::Validated,
    PublishCheckpoint::BeforeRename,
    PublishCheckpoint::Renamed,
];

fn scan_names(dir: &Path) -> Vec<String> {
    Scanner::with_defaults()
        .scan(dir)
        .unwrap()
        .iter()
        .map(|p| p.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect()
}

/// For each checkpoint, from inside the hook with the real stage path: the
/// stage is invisible to `admit`, `watch_admits`, a scan and the translator.
/// At `Renamed` the final file is admitted by a scan, so the same probe fails
/// when something is visible.
#[test]
fn the_real_stage_is_invisible_at_every_checkpoint() {
    for target in ALL_CHECKPOINTS {
        let (_base, root, mut translator) = root_and_translator();
        let dest = root.path.join("out.jpg");
        let probed = Cell::new(false);
        let mut seen_stage: Option<PathBuf> = None;
        let hooks = PublishHooks {
            at: Box::new(|cp, stage| {
                if cp != target {
                    return None;
                }
                probed.set(true);
                let name = stage.file_name().unwrap().to_string_lossy().into_owned();
                if cp == PublishCheckpoint::Renamed {
                    // The stage is gone and the final file is real.
                    assert!(!stage.exists(), "{cp:?}: the stage is still there");
                    assert!(admit(&dest).is_some(), "{cp:?}: final not admitted");
                    assert!(
                        scan_names(&root.path).iter().any(|n| n == "out.jpg"),
                        "{cp:?}: a scan missed the final file"
                    );
                    return None;
                }
                assert!(is_output_staging_name(&name), "{cp:?}: {name}");
                assert!(stage.exists(), "{cp:?}: no stage on disk");
                assert!(admit(stage).is_none(), "{cp:?}: admit took the stage");
                assert!(
                    watch_admits(stage).is_none(),
                    "{cp:?}: watch_admits took the stage"
                );
                let names = scan_names(&root.path);
                assert!(!names.contains(&name), "{cp:?}: scan returned {names:?}");
                let now = Instant::now();
                translator.feed(Ok(ev(EventKind::Create(CreateKind::File), stage)), now);
                translator.feed(
                    Ok(ev(
                        EventKind::Modify(ModifyKind::Data(DataChange::Any)),
                        stage,
                    )),
                    now,
                );
                translator.feed(Ok(ev(EventKind::Remove(RemoveKind::File), stage)), now);
                let got = translator.take_ready(now + fotella_catalog::RENAME_PAIR_WINDOW);
                assert_eq!(got, vec![], "{cp:?}: events escaped for the stage");
                seen_stage = Some(stage.to_path_buf());
                None
            }),
            ..PublishHooks::none()
        };
        let governor = MemoryGovernor::new(64 << 20).unwrap();
        let published = publish_new_verified_with(
            &dest,
            7,
            &governor,
            &CancelToken::new(),
            |w| {
                use std::io::Write;
                w.write_all(JPEG)?;
                Ok::<_, io::Error>(())
            },
            |_| Ok(()),
            hooks,
        )
        .unwrap_or_else(|e: PublishError<io::Error>| panic!("{target:?}: {e}"));
        assert!(probed.get(), "{target:?} never fired");
        assert_eq!(std::fs::read(&published.path).unwrap(), JPEG);
        if target != PublishCheckpoint::Renamed {
            assert!(seen_stage.is_some(), "{target:?}: no stage seen");
        }
    }
}

/// A real watcher on a root while a publish pauses at each step: the only
/// events are for the final name, and the final name does arrive.
#[test]
fn real_watcher_sees_only_the_final_name_of_a_publish() {
    let (_base, root, _t) = root_and_translator();
    let mut service = WatchService::new(ScanOptions::library_default());
    service.start(root.clone()).unwrap();
    // A healthy FSEvents arms in milliseconds. Some hosts' fseventsd takes far
    // longer to answer `FSEventStreamStart` (seen: 30 to 45 s when the test
    // binary sits in a `target/debug/deps` holding about a million entries).
    // While the state is still `Starting` that is the host, not the watcher, so
    // the test skips; any other state is a real failure.
    const ARM_WAIT: std::time::Duration = std::time::Duration::from_secs(15);
    let deadline = Instant::now() + ARM_WAIT;
    loop {
        match service.state(&root.id) {
            Some(RootWatchState::Watching) => break,
            Some(RootWatchState::Starting) if Instant::now() < deadline => {}
            Some(RootWatchState::Starting) => {
                eprintln!(
                    "skip: FSEventStreamStart did not return within {ARM_WAIT:?} \
                     (watch state still Starting); fseventsd on this host registers \
                     clients too slowly to exercise a real watcher"
                );
                return;
            }
            other => panic!("never reached Watching: {other:?}"),
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    // FSEvents can replay what just happened here; give it a moment to pass.
    std::thread::sleep(std::time::Duration::from_millis(300));

    let dest = root.path.join("out.jpg");
    let hooks = PublishHooks {
        at: Box::new(|_, _| {
            std::thread::sleep(std::time::Duration::from_millis(250));
            None
        }),
        ..PublishHooks::none()
    };
    let events = RefCell::new(Vec::new());
    publish_new_verified_with(
        &dest,
        7,
        &MemoryGovernor::new(64 << 20).unwrap(),
        &CancelToken::new(),
        |w| {
            use std::io::Write;
            w.write_all(JPEG)?;
            Ok::<_, io::Error>(())
        },
        |_| Ok(()),
        hooks,
    )
    .unwrap();
    let end = Instant::now() + std::time::Duration::from_secs(3);
    while Instant::now() < end {
        if let Some(e) = service.recv_timeout(std::time::Duration::from_millis(100)) {
            events.borrow_mut().push(e.kind);
        }
    }
    let events = events.into_inner();
    let mut saw_final = false;
    for kind in &events {
        match kind {
            WatchKind::Created { path }
            | WatchKind::Modified { path }
            // The rename into place reaches the watcher as an unpaired target,
            // because the stage name is dropped by the filter.
            | WatchKind::RenamedTo { path } => {
                assert_eq!(*path, dest, "an event for another name: {events:?}");
                saw_final = true;
            }
            other => panic!("unexpected watch event {other:?} in {events:?}"),
        }
    }
    assert!(saw_final, "no event for the final name: {events:?}");
    service.stop(&root.id);
}
