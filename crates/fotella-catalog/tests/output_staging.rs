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
