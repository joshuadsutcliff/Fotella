//! Phase 3 acceptance test: import, crash and resume (contract
//! `docs/2026-11-03-phase-3-import-journal-and-importstate-contract.md`,
//! sections 2, 3, 12 and 14).
//!
//! The roundtrip section covers commit order, the finished shoot and its erase,
//! two-pass recovery convergence, the R2 falsification through the real
//! uncached read, the verify seam and one destination collision. The crash
//! section (P3-I2) crashes at every checkpoint and every hit of a full run, and
//! the matrix sections name each fault row and each row of section 3. The library
//! section (P3-I3, contract section 17) drives every mutation and every row
//! assertion through the application seam, `AppLibrary`, and its store.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
use std::process::Command;

use fotella_app::fixtures;
use fotella_app::import::{
    Checkpoint, CheckpointKind, EraseNoticeKind, Fault, FaultHook, ImportError, ImportPlan,
    Importer,
};
use fotella_app::metadata::SidecarMetadata;
use fotella_app::sidecar::FOTELLA_SIDECAR;
use fotella_catalog::import::{
    encode_frame, encode_header, read_journal, shoot_erase_eligible, FailReason, ImportState,
    JournalError, MtimeGranularity, Record, ShootId, ShootView, SourceIdentity, StateDetail,
    TornTail,
};
use fotella_catalog::{hash_bytes, CatalogIndex, ImportJournal, PhotoRow, RootId, StoreError};
use fotella_core::durable::{self, UncachedRead, VerifyRead};
use fotella_ui::metadata::MetadataStore;

static COUNTER: AtomicU64 = AtomicU64::new(0);

#[cfg(target_os = "macos")]
struct MountedExfat(PathBuf);

#[cfg(target_os = "macos")]
impl Drop for MountedExfat {
    fn drop(&mut self) {
        let _ = Command::new("/usr/bin/hdiutil")
            .args(["detach", "-force"])
            .arg(&self.0)
            .output();
    }
}

/// A fresh layout: a card source dir, a library root with a dest subdir, and
/// an app-data dir holding the journal and the catalog database.
struct Fx {
    base: PathBuf,
    card: PathBuf,
    root: PathBuf,
    dest: PathBuf,
    journal: PathBuf,
    db: PathBuf,
}

impl Fx {
    fn new(name: &str) -> Fx {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!(
            "fotella-p3-import-{}-{name}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let base = base.canonicalize().unwrap();
        let card = base.join("card").join("DCIM");
        let root = base.join("library");
        let dest = root.join("2026-11-03");
        let data = base.join("appdata");
        for d in [&card, &dest, &data] {
            std::fs::create_dir_all(d).unwrap();
        }
        Fx {
            journal: data.join("journal"),
            db: data.join("catalog.sqlite"),
            base,
            card,
            root,
            dest,
        }
    }

    fn sources(&self, names: &[&str]) -> Vec<PathBuf> {
        names
            .iter()
            .map(|n| fixtures::write_photo(&self.card, n).unwrap())
            .collect()
    }

    /// A plan that requests erase.
    fn plan(&self, sources: Vec<PathBuf>) -> ImportPlan {
        ImportPlan {
            sources,
            root_dir: self.root.clone(),
            root: RootId::parse("fr-0123456789abcdef").unwrap(),
            dest_dir: self.dest.clone(),
            erase_requested: true,
        }
    }

    fn importer(&self) -> Importer {
        let mut library = fotella_catalog::Library::beside(&self.db).unwrap();
        if library.roots().is_empty() {
            let root = RootId::parse("fr-0123456789abcdef").unwrap();
            fs::write(
                self.root.join(fotella_catalog::ROOT_MARKER_NAME),
                root.marker_contents(),
            )
            .unwrap();
            let mut membership = CatalogIndex::open(&self.db).unwrap();
            match library.add_root(&self.root, &mut membership).unwrap() {
                fotella_catalog::AddOutcome::Added(added) => assert_eq!(added.id, root),
                other => panic!("expected membership root to be added, got {other:?}"),
            }
        }
        let journal = ImportJournal::open(&self.journal).unwrap();
        let metadata = SidecarMetadata::new(CatalogIndex::open(&self.db).unwrap(), None);
        Importer::new(
            journal,
            metadata,
            CatalogIndex::open(&self.db).unwrap(),
            &self.db,
        )
    }

    fn cleanup(self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

/// Every record of the single shoot file in `journal`, read from disk.
fn disk_records(journal: &Path) -> Vec<Record> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(journal).unwrap() {
        let p = e.unwrap().path();
        if p.extension().and_then(|x| x.to_str()) == Some("fjournal") {
            out.extend(read_journal(&p).unwrap().records);
        }
    }
    out
}

fn journal_bytes(journal: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out: Vec<_> = std::fs::read_dir(journal)
        .unwrap()
        .map(|e| {
            let p = e.unwrap().path();
            let b = std::fs::read(&p).unwrap();
            (p, b)
        })
        .collect();
    out.sort();
    out
}

/// Every file under `dir`, recursively, with its bytes.
fn tree(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else {
                let b = std::fs::read(&p).unwrap();
                out.push((p, b));
            }
        }
    }
    out.sort();
    out
}

fn latest(imp: &Importer, shoot: ShootId, entry: u32) -> StateDetail {
    imp.journal().latest_detail(shoot, entry).unwrap().unwrap()
}

fn no_staging_left(dest: &Path) -> bool {
    std::fs::read_dir(dest).unwrap().all(|e| {
        let n = e.unwrap().file_name();
        let n = n.to_string_lossy();
        !(n.starts_with(".fotella-import-") && n.ends_with(".part"))
    })
}

fn entry_chain(entry: u32) -> Vec<Checkpoint> {
    vec![
        Checkpoint::SourceStatBeforeCopy { entry },
        Checkpoint::SourceOpen { entry },
        Checkpoint::StagingCreate { entry },
        Checkpoint::StagingWrite { entry },
        Checkpoint::StagingFlush { entry },
        Checkpoint::StagedAppend { entry },
        Checkpoint::Rename { entry },
        Checkpoint::DestParentSync { entry },
        Checkpoint::DestFileKey { entry },
        Checkpoint::PublishedAppend { entry },
        Checkpoint::VerifyRead { entry },
        Checkpoint::SourceRestat { entry },
        Checkpoint::VerifiedAppend { entry },
        Checkpoint::SidecarWrite { entry },
        Checkpoint::IndexUpsert { entry },
        Checkpoint::Rehash { entry },
        Checkpoint::RecordHash { entry },
        Checkpoint::Projection { entry },
        Checkpoint::MembershipWrite { entry },
        Checkpoint::CatalogedAppend { entry },
        Checkpoint::EntryCataloged { entry },
    ]
}

/// Flip one byte in place: no truncate, same inode.
fn flip_byte(path: &Path, at: u64) {
    use std::io::{Read, Seek, SeekFrom, Write};
    let mut f = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .unwrap();
    let mut b = [0u8; 1];
    f.seek(SeekFrom::Start(at)).unwrap();
    f.read_exact(&mut b).unwrap();
    f.seek(SeekFrom::Start(at)).unwrap();
    f.write_all(&[b[0] ^ 0xff]).unwrap();
    durable::flush_file(&f).unwrap();
}

/// A verify read that delegates to the real uncached read and counts calls.
struct Counting(Arc<AtomicUsize>);

impl VerifyRead for Counting {
    fn len_and_blake3(&self, path: &Path) -> std::io::Result<(u64, [u8; 32])> {
        self.0.fetch_add(1, Ordering::SeqCst);
        UncachedRead.len_and_blake3(path)
    }
}

/// Import three sources and erase them, returning the fixture, the importer,
/// the shoot, the sources and their original bytes.
fn finished_shoot(name: &str) -> (Fx, Importer, ShootId, Vec<PathBuf>, Vec<Vec<u8>>) {
    let fx = Fx::new(name);
    let sources = fx.sources(&["a.jpg", "b.jpg", "c.jpg"]);
    let originals: Vec<Vec<u8>> = sources.iter().map(|s| std::fs::read(s).unwrap()).collect();
    let mut imp = fx.importer();
    let shoot = imp.run(&fx.plan(sources.clone())).unwrap();
    (fx, imp, shoot, sources, originals)
}

// --- roundtrip ---

#[test]
fn import_commit_order_is_durable_step_by_step() {
    let fx = Fx::new("order");
    let sources = fx.sources(&["a.jpg", "b.jpg", "c.jpg"]);
    let n = sources.len() as u32;
    let checks = Arc::new(AtomicUsize::new(0));
    let ck = checks.clone();
    let (journal, dest, db) = (fx.journal.clone(), fx.dest.clone(), fx.db.clone());
    let source_bytes: Vec<Vec<u8>> = sources.iter().map(|s| std::fs::read(s).unwrap()).collect();
    let dests: Vec<PathBuf> = ["a.jpg", "b.jpg", "c.jpg"]
        .iter()
        .map(|x| fx.dest.join(x))
        .collect();
    let observer = move |step: &Checkpoint| match step {
        Checkpoint::SealAppend => {
            // Every intent durable on disk before the first byte.
            let intents = disk_records(&journal)
                .iter()
                .filter(|r| matches!(r, Record::Intent { .. }))
                .count();
            assert_eq!(intents, n as usize);
            assert_eq!(std::fs::read_dir(&dest).unwrap().count(), 0);
            ck.fetch_add(1, Ordering::SeqCst);
        }
        Checkpoint::CatalogedAppend { entry } => {
            let e = *entry as usize;
            assert!(dest.join(FOTELLA_SIDECAR).is_file());
            let index = CatalogIndex::open(&db).unwrap();
            let row = index.photo(&dests[e]).unwrap().expect("index row");
            assert_eq!(
                row.content_hash.as_deref(),
                Some(hash_bytes(&source_bytes[e]).as_str())
            );
            ck.fetch_add(1, Ordering::SeqCst);
        }
        Checkpoint::EntryCataloged { entry } => {
            let view = ShootView::from_records(&disk_records(&journal)).unwrap();
            assert_eq!(shoot_erase_eligible(&view), *entry == n - 1);
            ck.fetch_add(1, Ordering::SeqCst);
        }
        _ => {}
    };
    let hook = FaultHook::new().observe(Box::new(observer));
    let trace = hook.trace();
    let mut imp = fx.importer().with_fault_hook(hook);
    imp.run(&fx.plan(sources)).unwrap();

    let mut want = vec![Checkpoint::ShootOpenAppend];
    for entry in 0..n {
        want.push(Checkpoint::SourceStatForIntent { entry });
        want.push(Checkpoint::IntentAppend { entry });
    }
    want.push(Checkpoint::SealAppend);
    for entry in 0..n {
        want.extend(entry_chain(entry));
    }
    assert_eq!(*trace.lock().unwrap(), want);
    assert_eq!(checks.load(Ordering::SeqCst), 1 + 2 * n as usize);
    drop(imp);
    fx.cleanup();
}

#[test]
fn import_finished_shoot_is_cataloged_then_erased() {
    let (fx, mut imp, shoot, sources, originals) = finished_shoot("finished");
    for (i, orig) in originals.iter().enumerate() {
        let name = sources[i].file_name().unwrap();
        assert_eq!(&std::fs::read(fx.dest.join(name)).unwrap(), orig);
        assert!(matches!(
            latest(&imp, shoot, i as u32),
            StateDetail::Cataloged { .. }
        ));
    }
    assert!(no_staging_left(&fx.dest));
    assert!(imp.journal().erase_eligible(shoot).unwrap());

    let report = imp.erase(shoot).unwrap();
    assert_eq!(report.blocked, None);
    assert_eq!(report.erased, vec![0, 1, 2]);
    for (i, orig) in originals.iter().enumerate() {
        assert!(!sources[i].exists());
        assert_eq!(latest(&imp, shoot, i as u32), StateDetail::Erased);
        let name = sources[i].file_name().unwrap();
        assert_eq!(&std::fs::read(fx.dest.join(name)).unwrap(), orig);
    }
    drop(imp);
    fx.cleanup();
}

#[test]
fn import_recover_converges_over_a_finished_shoot() {
    let (fx, mut imp, shoot, _, _) = finished_shoot("converge");
    imp.erase(shoot).unwrap();
    let journal = journal_bytes(&fx.journal);
    let library = tree(&fx.root);
    imp.recover().unwrap();
    assert_eq!(journal_bytes(&fx.journal), journal);
    assert_eq!(tree(&fx.root), library);
    imp.recover().unwrap();
    assert_eq!(journal_bytes(&fx.journal), journal);
    assert_eq!(tree(&fx.root), library);
    drop(imp);
    // A fresh engine over the same journal converges too.
    let mut again = fx.importer();
    again.recover().unwrap();
    assert_eq!(journal_bytes(&fx.journal), journal);
    assert_eq!(tree(&fx.root), library);
    drop(again);
    fx.cleanup();
}

#[test]
fn import_on_disk_mutation_after_publish_fails_verify_and_blocks_erase() {
    let fx = Fx::new("falsify");
    let sources = fx.sources(&["a.jpg", "b.jpg", "c.jpg"]);
    let original0 = std::fs::read(&sources[0]).unwrap();
    let target = fx.dest.join("a.jpg");
    let observer = move |step: &Checkpoint| {
        if *step == (Checkpoint::VerifyRead { entry: 0 }) {
            flip_byte(&target, 100);
        }
    };
    let hook = FaultHook::new().observe(Box::new(observer));
    let trace = hook.trace();
    let mut imp = fx.importer().with_fault_hook(hook);
    let shoot = imp.run(&fx.plan(sources.clone())).unwrap();

    assert_eq!(
        latest(&imp, shoot, 0),
        StateDetail::Failed {
            reason: FailReason::VerifyMismatch,
            text: None
        }
    );
    let steps = trace.lock().unwrap().clone();
    let at = steps
        .iter()
        .position(|s| *s == Checkpoint::VerifyRead { entry: 0 })
        .unwrap();
    assert_eq!(
        steps[at..at + 5],
        [
            Checkpoint::VerifyRead { entry: 0 },
            Checkpoint::MismatchKeyRead { entry: 0 },
            Checkpoint::MismatchDestRemove { entry: 0 },
            Checkpoint::MismatchParentSync { entry: 0 },
            Checkpoint::FailedAppend { entry: 0 },
        ]
    );
    assert!(!fx.dest.join("a.jpg").exists());
    assert_eq!(std::fs::read(&sources[0]).unwrap(), original0);
    for entry in 1..3 {
        assert!(matches!(
            latest(&imp, shoot, entry),
            StateDetail::Cataloged { .. }
        ));
    }
    assert!(!imp.journal().erase_eligible(shoot).unwrap());
    let report = imp.erase(shoot).unwrap();
    assert!(report.blocked.is_some());
    assert!(report.erased.is_empty());
    assert!(sources.iter().all(|s| s.exists()));
    assert_eq!(
        imp.journal().view(shoot).unwrap().entries[0],
        ImportState::Failed
    );
    drop(imp);
    fx.cleanup();
}

#[test]
fn import_verification_goes_through_the_seam_once_per_entry() {
    let fx = Fx::new("seam");
    let sources = fx.sources(&["a.jpg", "b.jpg", "c.jpg"]);
    let calls = Arc::new(AtomicUsize::new(0));
    let mut imp = fx.importer().with_verify(Box::new(Counting(calls.clone())));
    let shoot = imp.run(&fx.plan(sources)).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert!(imp.journal().erase_eligible(shoot).unwrap());
    drop(imp);
    fx.cleanup();
}

#[test]
fn import_destination_collision_leaves_the_existing_file() {
    let fx = Fx::new("collision");
    let sources = fx.sources(&["a.jpg", "b.jpg", "c.jpg"]);
    let unrelated = b"not a photo, already here".to_vec();
    std::fs::write(fx.dest.join("b.jpg"), &unrelated).unwrap();
    let original1 = std::fs::read(&sources[1]).unwrap();
    // WI-16: a name taken before the run gets a numeric suffix at planning,
    // so the file must appear after the intents for the drive guard to fire.
    std::fs::remove_file(fx.dest.join("b.jpg")).unwrap();
    let plant = fx.dest.join("b.jpg");
    let unrelated_copy = unrelated.clone();
    let hook = FaultHook::new().observe(Box::new(move |cp| {
        if *cp == Checkpoint::SealAppend {
            std::fs::write(&plant, &unrelated_copy).unwrap();
        }
    }));
    let mut imp = fx.importer().with_fault_hook(hook);
    let shoot = imp.run(&fx.plan(sources.clone())).unwrap();
    assert_eq!(
        latest(&imp, shoot, 1),
        StateDetail::Failed {
            reason: FailReason::DestinationCollision,
            text: None
        }
    );
    assert_eq!(std::fs::read(fx.dest.join("b.jpg")).unwrap(), unrelated);
    assert_eq!(std::fs::read(&sources[1]).unwrap(), original1);
    for entry in [0, 2] {
        assert!(matches!(
            latest(&imp, shoot, entry),
            StateDetail::Cataloged { .. }
        ));
    }
    assert!(no_staging_left(&fx.dest));
    assert!(!imp.journal().erase_eligible(shoot).unwrap());
    drop(imp);
    fx.cleanup();
}

// --- crash section helpers ---

const NAMES: [&str; 3] = ["a.jpg", "b.jpg", "c.jpg"];
const FOREIGN: &[u8] = b"not ours, not a photo, already here";

/// The whole durable state of a fixture, read from disk.
#[derive(Debug, PartialEq)]
struct Snapshot {
    journal: Vec<(PathBuf, Vec<u8>)>,
    dest: Vec<(PathBuf, String)>,
    source: Vec<(PathBuf, String)>,
    rows: Vec<PhotoRow>,
}

fn hashed_tree(dir: &Path) -> Vec<(PathBuf, String)> {
    tree(dir)
        .into_iter()
        .map(|(p, b)| (p, hash_bytes(&b).as_str().to_string()))
        .collect()
}

fn snapshot(fx: &Fx) -> Snapshot {
    let index = CatalogIndex::open(&fx.db).unwrap();
    let rows = index
        .all_paths()
        .unwrap()
        .into_iter()
        .map(|p| index.photo(&p).unwrap().unwrap())
        .collect();
    let journal = if fx.journal.is_dir() {
        journal_bytes(&fx.journal)
    } else {
        Vec::new()
    };
    Snapshot {
        journal,
        dest: hashed_tree(&fx.dest),
        source: hashed_tree(&fx.card),
        rows,
    }
}

fn assert_same(a: &Snapshot, b: &Snapshot, pass: &str) {
    assert_eq!(a.journal, b.journal, "journal differs on {pass}");
    assert_eq!(a.dest, b.dest, "destination differs on {pass}");
    assert_eq!(a.source, b.source, "source differs on {pass}");
    assert_eq!(a.rows, b.rows, "rows differ on {pass}");
}

/// Reopen from disk and recover three times, on the same importer and then a
/// fresh one. The second and third pass must change nothing. `expect` runs
/// over the first result.
fn converge(fx: &Fx, expect: impl FnOnce(&Importer, &Snapshot)) {
    let mut imp = fx.importer();
    imp.recover().unwrap();
    let s1 = snapshot(fx);
    imp.recover().unwrap();
    assert_same(&s1, &snapshot(fx), "the second recover");
    expect(&imp, &s1);
    drop(imp);
    let mut fresh = fx.importer();
    fresh.recover().unwrap();
    assert_same(&s1, &snapshot(fx), "the third recover");
}

/// A three-source shoot in a fresh fixture.
struct Scene {
    fx: Fx,
    sources: Vec<PathBuf>,
    originals: Vec<Vec<u8>>,
    erase: bool,
}

impl Scene {
    fn new(name: &str, erase: bool) -> Scene {
        let fx = Fx::new(name);
        let sources = fx.sources(&NAMES);
        let originals = sources.iter().map(|s| fs::read(s).unwrap()).collect();
        Scene {
            fx,
            sources,
            originals,
            erase,
        }
    }

    fn plan(&self) -> ImportPlan {
        ImportPlan {
            erase_requested: self.erase,
            ..self.fx.plan(self.sources.clone())
        }
    }

    fn dest(&self, entry: usize) -> PathBuf {
        self.fx.dest.join(NAMES[entry])
    }

    /// The only shoot on disk, if any.
    fn shoot(&self) -> Option<ShootId> {
        ImportJournal::open(&self.fx.journal)
            .unwrap()
            .shoots()
            .first()
            .copied()
    }

    fn staging(&self, entry: u32) -> PathBuf {
        let shoot = self.shoot().unwrap();
        self.fx
            .dest
            .join(fotella_catalog::staging_name(shoot, entry))
    }

    fn quarantine(&self, entry: usize) -> PathBuf {
        self.sources[entry].with_file_name(format!(
            "{}.fotella-erase-{}-{entry}",
            NAMES[entry],
            self.shoot().unwrap()
        ))
    }

    fn run(&self, hook: FaultHook) -> Result<ShootId, ImportError> {
        let mut imp = self.fx.importer().with_fault_hook(hook);
        imp.run(&self.plan())
    }

    fn recover(&self, hook: FaultHook) -> Result<(), ImportError> {
        let mut imp = self.fx.importer().with_fault_hook(hook);
        imp.recover().map(|_| ())
    }

    /// A run that must crash at `at`.
    fn crash_run(&self, at: Checkpoint) {
        let hook = FaultHook::new().arm(at.clone(), Fault::Crash);
        assert_eq!(self.run(hook), Err(ImportError::Crashed(at)));
    }

    /// A run with no fault, ending with every entry settled.
    fn finish(&self) -> ShootId {
        self.run(FaultHook::new()).unwrap()
    }

    /// A shoot through the public store with `change` applied to each
    /// recorded identity, sealed, with nothing copied.
    fn manual(&self, change: impl Fn(u32, &mut SourceIdentity)) -> ShootId {
        let mut journal = ImportJournal::open(&self.fx.journal).unwrap();
        let root = RootId::parse("fr-0123456789abcdef").unwrap();
        let shoot = journal.begin_shoot(root, self.erase).unwrap();
        for (i, s) in self.sources.iter().enumerate() {
            let st = durable::stat_source(s).unwrap();
            let mut id = SourceIdentity {
                path: st.path,
                len: st.len,
                mtime_secs: st.mtime_secs,
                mtime_nanos: st.mtime_nanos,
                granularity: MtimeGranularity::Fine,
                device: st.device,
            };
            change(i as u32, &mut id);
            journal
                .add_intent(shoot, i as u32, id, self.dest(i))
                .unwrap();
        }
        journal.seal(shoot, 3).unwrap();
        shoot
    }

    /// Fresh from disk.
    fn states(&self) -> Vec<Option<ImportState>> {
        let journal = ImportJournal::open(&self.fx.journal).unwrap();
        let Some(shoot) = journal.shoots().first().copied() else {
            return vec![None; 3];
        };
        (0..3)
            .map(|e| journal.latest_detail(shoot, e).unwrap().map(|d| d.state()))
            .collect()
    }

    fn detail(&self, entry: u32) -> StateDetail {
        let journal = ImportJournal::open(&self.fx.journal).unwrap();
        let shoot = journal.shoots()[0];
        journal.latest_detail(shoot, entry).unwrap().unwrap()
    }

    fn eligible(&self) -> bool {
        let journal = ImportJournal::open(&self.fx.journal).unwrap();
        journal.erase_eligible(journal.shoots()[0]).unwrap()
    }

    fn row(&self, entry: usize) -> Option<PhotoRow> {
        CatalogIndex::open(&self.fx.db)
            .unwrap()
            .photo(self.dest(entry))
            .unwrap()
    }

    fn assert_entry_in_library(&self, entry: usize) {
        assert_eq!(fs::read(self.dest(entry)).unwrap(), self.originals[entry]);
        let row = self.row(entry).expect("index row");
        assert_eq!(
            row.content_hash.as_deref(),
            Some(hash_bytes(&self.originals[entry]).as_str())
        );
    }

    fn reason(&self, entry: u32) -> FailReason {
        match self.detail(entry) {
            StateDetail::Failed { reason, .. } => reason,
            other => panic!("entry {entry} is {other:?}, not failed"),
        }
    }

    /// Entries 0 and 2 cataloged, entry 1 failed for `reason` with no row,
    /// erase blocked, all sources present, no staging.
    fn assert_entry1_failed(&self, reason: FailReason) {
        use ImportState as S;
        assert_eq!(self.reason(1), reason);
        let st = self.states();
        assert_eq!((st[0], st[2]), (Some(S::Cataloged), Some(S::Cataloged)));
        self.assert_entry_in_library(0);
        self.assert_entry_in_library(2);
        assert!(self.row(1).is_none());
        assert!(!self.eligible());
        assert!(self.sources.iter().all(|s| s.exists()));
        assert_eq!(fs::read(&self.sources[0]).unwrap(), self.originals[0]);
        assert_eq!(fs::read(&self.sources[2]).unwrap(), self.originals[2]);
        assert!(no_staging_left(&self.fx.dest));
    }

    fn check(&self, post: &Post) {
        use ImportState as S;
        assert!(no_staging_left(&self.fx.dest));
        match post {
            Post::NoShoot => {
                assert!(self.shoot().is_none());
                for (s, o) in self.sources.iter().zip(&self.originals) {
                    assert_eq!(&fs::read(s).unwrap(), o);
                }
                assert!(CatalogIndex::open(&self.fx.db)
                    .unwrap()
                    .all_paths()
                    .unwrap()
                    .is_empty());
            }
            Post::Done => {
                let want = if self.erase { S::Erased } else { S::Cataloged };
                assert_eq!(self.states(), vec![Some(want); 3]);
                assert!(self.eligible());
                for i in 0..3 {
                    self.assert_entry_in_library(i);
                    if self.erase {
                        assert!(!self.sources[i].exists());
                    } else {
                        assert_eq!(fs::read(&self.sources[i]).unwrap(), self.originals[i]);
                    }
                }
            }
            Post::Unsealed(n) => {
                let j = ImportJournal::open(&self.fx.journal).unwrap();
                assert_eq!(j.view(j.shoots()[0]).unwrap().sealed, None);
                assert!(!self.eligible());
                let st = self.states();
                for (i, state) in st.iter().enumerate() {
                    assert_eq!(fs::read(&self.sources[i]).unwrap(), self.originals[i]);
                    if i < *n {
                        assert_eq!(*state, Some(S::Cataloged));
                        self.assert_entry_in_library(i);
                    } else {
                        assert_eq!(*state, None);
                        assert!(!self.dest(i).exists());
                        assert!(self.row(i).is_none());
                    }
                }
            }
            Post::Failed1(reason) => {
                self.assert_entry1_failed(*reason);
                if *reason == FailReason::DestinationCollision {
                    assert_eq!(fs::read(self.dest(1)).unwrap(), FOREIGN);
                } else {
                    assert!(!self.dest(1).exists());
                }
            }
        }
    }

    fn cleanup(self) {
        self.fx.cleanup();
    }
}

/// The expected state after recovery, from contract sections 2, 3 and 12.
#[derive(Debug)]
enum Post {
    /// No shoot file remains and nothing was imported.
    NoShoot,
    /// Every entry `erased` with the source gone when erase was requested,
    /// otherwise every entry `cataloged` with the source present.
    Done,
    /// The manifest never sealed: the first n entries `cataloged`, no erase.
    Unsealed(usize),
    /// Entry 1 `failed` for this reason; entries 0 and 2 `cataloged`.
    Failed1(FailReason),
}

/// How a case reaches its checkpoint.
enum Act {
    /// `run` with this script added to the crash.
    Run(fn(&Scene, FaultHook) -> FaultHook),
    /// A clean `run`, then `erase` crashes. Erase-requested only.
    Erase,
    /// This preparation, then `recover` crashes.
    Recover(fn(&Scene)),
    /// This preparation, then `recover` crashes inside its erase. Erase-requested
    /// only.
    RecoverErase(fn(&Scene)),
}

/// The state read fresh from disk after the crash, for entry 1's paths.
struct Pre {
    states: [Option<ImportState>; 3],
    staging: bool,
    dest: bool,
    source: bool,
}

struct Case {
    at: Checkpoint,
    act: Act,
    pre: Pre,
    /// The section 3 row recovery lands on, for the failure message.
    row: &'static str,
    post: Post,
}

fn none(_: &Scene, h: FaultHook) -> FaultHook {
    h
}

fn run_case(name: &str, case: fn() -> Case) {
    for erase in [true, false] {
        let c = case();
        if matches!(c.act, Act::Erase | Act::RecoverErase(_)) && !erase {
            continue;
        }
        let sc = Scene::new(name, erase);
        let crash = FaultHook::new();
        let got = match c.act {
            Act::Run(script) => {
                let hook = script(&sc, crash).arm(c.at.clone(), Fault::Crash);
                sc.run(hook).map(|_| ())
            }
            Act::Erase => {
                let shoot = sc.finish();
                let hook = crash.arm(c.at.clone(), Fault::Crash);
                let mut imp = sc.fx.importer().with_fault_hook(hook);
                imp.erase(shoot).map(|_| ())
            }
            Act::Recover(prep) | Act::RecoverErase(prep) => {
                prep(&sc);
                sc.recover(crash.arm(c.at.clone(), Fault::Crash))
            }
        };
        assert_eq!(got, Err(ImportError::Crashed(c.at.clone())), "{name}");
        let ctx = format!("{name}, erase {erase}, row {}", c.row);
        assert_eq!(sc.states(), c.pre.states.to_vec(), "PRE states: {ctx}");
        let staging_there = sc.shoot().is_some_and(|_| {
            !sc.states().iter().all(Option::is_none) && exists_quiet(&sc.staging(1))
        });
        assert_eq!(staging_there, c.pre.staging, "PRE staging: {ctx}");
        assert_eq!(sc.dest(1).exists(), c.pre.dest, "PRE destination: {ctx}");
        assert_eq!(sc.sources[1].exists(), c.pre.source, "PRE source: {ctx}");
        let source1 = fs::read(&sc.sources[1]).ok();
        converge(&sc.fx, |_, _| {});
        sc.check(&c.post);
        if let Post::Failed1(_) | Post::Unsealed(_) = c.post {
            assert_eq!(fs::read(&sc.sources[1]).ok(), source1, "POST source: {ctx}");
        }
        sc.cleanup();
    }
}

fn exists_quiet(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok()
}

macro_rules! crash_cases {
    ($($name:ident, $kind:ident => $case:expr;)*) => {
        $(#[test]
        fn $name() {
            run_case(stringify!($name), || $case);
        })*
        /// One kind per named test above.
        const NAMED_KINDS: &[CheckpointKind] = &[$(CheckpointKind::$kind),*];
    };
}

use ImportState::{
    Cataloged as C, Erased as Er, Intent as I, Published as P, Staged as St, Verified as V,
};

/// `[cataloged, this, intent]`: entry 0 finished, entry 2 not started.
fn at_entry1(state: ImportState, staging: bool, dest: bool) -> Pre {
    Pre {
        states: [Some(C), Some(state), Some(I)],
        staging,
        dest,
        source: true,
    }
}

fn run_case_at(at: Checkpoint, pre: Pre, row: &'static str, post: Post) -> Case {
    Case {
        at,
        act: Act::Run(none),
        pre,
        row,
        post,
    }
}

fn scripted(
    at: Checkpoint,
    script: fn(&Scene, FaultHook) -> FaultHook,
    pre: Pre,
    row: &'static str,
    post: Post,
) -> Case {
    Case {
        at,
        act: Act::Run(script),
        pre,
        row,
        post,
    }
}

fn recovering(at: Checkpoint, prep: fn(&Scene), pre: Pre, row: &'static str, post: Post) -> Case {
    Case {
        at,
        act: Act::Recover(prep),
        pre,
        row,
        post,
    }
}

fn erasing(at: Checkpoint, states: [ImportState; 3], source: bool) -> Case {
    Case {
        at,
        act: Act::Erase,
        pre: Pre {
            states: states.map(Some),
            staging: false,
            dest: true,
            source,
        },
        row: "cataloged, erase requested, eligible",
        post: Post::Done,
    }
}

fn tamper_at_verify(sc: &Scene, h: FaultHook) -> FaultHook {
    let dest = sc.dest(1);
    h.observe(Box::new(move |cp| {
        if *cp == (Checkpoint::VerifyRead { entry: 1 }) {
            flip_byte(&dest, 100);
        }
    }))
}

fn partial_full(_: &Scene, h: FaultHook) -> FaultHook {
    h.arm(
        Checkpoint::StagingWrite { entry: 1 },
        Fault::PartialWrite(std::io::ErrorKind::StorageFull),
    )
}

fn grow_at_open(sc: &Scene, h: FaultHook) -> FaultHook {
    let source = sc.sources[1].clone();
    h.observe(Box::new(move |cp| {
        if *cp == (Checkpoint::SourceOpen { entry: 1 }) {
            let mut b = fs::read(&source).unwrap();
            b.extend_from_slice(b"grown");
            fs::write(&source, b).unwrap();
        }
    }))
}

fn plant_at_rename(sc: &Scene, h: FaultHook) -> FaultHook {
    let dest = sc.dest(1);
    h.observe(Box::new(move |cp| {
        if *cp == (Checkpoint::Rename { entry: 1 }) && !dest.exists() {
            fs::write(&dest, FOREIGN).unwrap();
        }
    }))
}

fn cancel_at_staged(_: &Scene, h: FaultHook) -> FaultHook {
    h.arm(Checkpoint::StagedAppend { entry: 1 }, Fault::Cancel)
}

fn two_second_hour_shift(entry: u32, id: &mut SourceIdentity) {
    if entry == 1 {
        id.granularity = MtimeGranularity::TwoSecond;
        id.mtime_secs += 3600;
    }
}

const ROW_INTENT_NEITHER: &str = "intent, neither: rerun";
const ROW_INTENT_STAGING: &str = "intent, staging present: remove and rerun";
const ROW_STAGED_MATCH: &str = "staged, staging match: continue";
const ROW_STAGED_ADOPT: &str = "staged, staging absent, destination match: adopt";
const ROW_STAGED_NEITHER: &str = "staged, neither: recopy";
const ROW_PUBLISHED: &str = "published, destination present: continue";
const ROW_VERIFIED: &str = "verified: continue to cataloged";

crash_cases! {
    crash_at_shoot_open_append, ShootOpenAppend => run_case_at(
        Checkpoint::ShootOpenAppend,
        Pre { states: [None; 3], staging: false, dest: false, source: true },
        "no shoot file: nothing to recover", Post::NoShoot);
    crash_at_source_stat_for_intent, SourceStatForIntent => run_case_at(
        Checkpoint::SourceStatForIntent { entry: 1 },
        Pre { states: [Some(I), None, None], staging: false, dest: false, source: true },
        "unsealed: drive recorded intents, never erase", Post::Unsealed(1));
    crash_at_intent_append, IntentAppend => run_case_at(
        Checkpoint::IntentAppend { entry: 1 },
        Pre { states: [Some(I), None, None], staging: false, dest: false, source: true },
        "unsealed: drive recorded intents, never erase", Post::Unsealed(1));
    crash_at_seal_append, SealAppend => run_case_at(
        Checkpoint::SealAppend,
        Pre { states: [Some(I); 3], staging: false, dest: false, source: true },
        "unsealed: drive recorded intents, never erase", Post::Unsealed(3));
    crash_at_stale_staging_remove, StaleStagingRemove => recovering(
        Checkpoint::StaleStagingRemove { entry: 1 },
        |sc| sc.crash_run(Checkpoint::StagingFlush { entry: 1 }),
        at_entry1(I, true, false), ROW_INTENT_STAGING, Post::Done);
    crash_at_staging_recheck, StagingRecheck => recovering(
        Checkpoint::StagingRecheck { entry: 1 },
        |sc| sc.crash_run(Checkpoint::Rename { entry: 1 }),
        at_entry1(St, true, false), ROW_STAGED_MATCH, Post::Done);
    crash_at_destination_recheck, DestinationRecheck => recovering(
        Checkpoint::DestinationRecheck { entry: 1 },
        |sc| sc.crash_run(Checkpoint::DestFileKey { entry: 1 }),
        at_entry1(St, false, true), ROW_STAGED_ADOPT, Post::Done);
    crash_at_mismatch_staging_remove, MismatchStagingRemove => recovering(
        Checkpoint::MismatchStagingRemove { entry: 1 },
        |sc| {
            sc.crash_run(Checkpoint::Rename { entry: 1 });
            flip_byte(&sc.staging(1), 100);
        },
        at_entry1(St, true, false), "staged, staging mismatch: remove, identical recopy",
        Post::Done);
    crash_at_source_stat_before_copy, SourceStatBeforeCopy => run_case_at(
        Checkpoint::SourceStatBeforeCopy { entry: 1 },
        at_entry1(I, false, false), ROW_INTENT_NEITHER, Post::Done);
    crash_at_source_open, SourceOpen => run_case_at(
        Checkpoint::SourceOpen { entry: 1 },
        at_entry1(I, false, false), ROW_INTENT_NEITHER, Post::Done);
    crash_at_staging_create, StagingCreate => run_case_at(
        Checkpoint::StagingCreate { entry: 1 },
        at_entry1(I, false, false), ROW_INTENT_NEITHER, Post::Done);
    crash_at_staging_write, StagingWrite => run_case_at(
        Checkpoint::StagingWrite { entry: 1 },
        at_entry1(I, true, false), ROW_INTENT_STAGING, Post::Done);
    crash_at_staging_flush, StagingFlush => run_case_at(
        Checkpoint::StagingFlush { entry: 1 },
        at_entry1(I, true, false), ROW_INTENT_STAGING, Post::Done);
    crash_at_staging_discard_after_copy_failure, StagingDiscardAfterCopyFailure => scripted(
        Checkpoint::StagingDiscardAfterCopyFailure { entry: 1 }, partial_full,
        at_entry1(I, true, false), ROW_INTENT_STAGING, Post::Done);
    crash_at_staging_discard_after_change, StagingDiscardAfterChange => scripted(
        Checkpoint::StagingDiscardAfterChange { entry: 1 }, grow_at_open,
        at_entry1(I, true, false), "intent, staging present: rerun, the re-stat refuses",
        Post::Failed1(FailReason::SourceChanged));
    crash_at_staged_append, StagedAppend => run_case_at(
        Checkpoint::StagedAppend { entry: 1 },
        at_entry1(I, true, false), ROW_INTENT_STAGING, Post::Done);
    crash_at_rename, Rename => run_case_at(
        Checkpoint::Rename { entry: 1 },
        at_entry1(St, true, false), ROW_STAGED_MATCH, Post::Done);
    crash_at_staging_discard_after_rename_failure, StagingDiscardAfterRenameFailure => scripted(
        Checkpoint::StagingDiscardAfterRenameFailure { entry: 1 }, plant_at_rename,
        at_entry1(St, true, true), "staged, staging match: the rename refuses",
        Post::Failed1(FailReason::DestinationCollision));
    crash_at_dest_parent_sync, DestParentSync => run_case_at(
        Checkpoint::DestParentSync { entry: 1 },
        at_entry1(St, false, true), ROW_STAGED_ADOPT, Post::Done);
    crash_at_dest_file_key, DestFileKey => run_case_at(
        Checkpoint::DestFileKey { entry: 1 },
        at_entry1(St, false, true), ROW_STAGED_ADOPT, Post::Done);
    crash_at_published_append, PublishedAppend => run_case_at(
        Checkpoint::PublishedAppend { entry: 1 },
        at_entry1(St, false, true), ROW_STAGED_ADOPT, Post::Done);
    crash_at_recovery_parent_sync, RecoveryParentSync => recovering(
        Checkpoint::RecoveryParentSync { entry: 1 },
        |sc| sc.crash_run(Checkpoint::VerifyRead { entry: 1 }),
        at_entry1(P, false, true), ROW_PUBLISHED, Post::Done);
    crash_at_verify_read, VerifyRead => run_case_at(
        Checkpoint::VerifyRead { entry: 1 },
        at_entry1(P, false, true), ROW_PUBLISHED, Post::Done);
    crash_at_mismatch_key_read, MismatchKeyRead => scripted(
        Checkpoint::MismatchKeyRead { entry: 1 }, tamper_at_verify,
        at_entry1(P, false, true), "published, destination present: re-verify mismatches",
        Post::Failed1(FailReason::VerifyMismatch));
    crash_at_mismatch_dest_remove, MismatchDestRemove => scripted(
        Checkpoint::MismatchDestRemove { entry: 1 }, tamper_at_verify,
        at_entry1(P, false, true), "published, destination present: re-verify mismatches",
        Post::Failed1(FailReason::VerifyMismatch));
    crash_at_mismatch_parent_sync, MismatchParentSync => scripted(
        Checkpoint::MismatchParentSync { entry: 1 }, tamper_at_verify,
        at_entry1(P, false, false), "published, destination absent: failed(io)",
        Post::Failed1(FailReason::Io));
    crash_at_source_restat, SourceRestat => run_case_at(
        Checkpoint::SourceRestat { entry: 1 },
        at_entry1(P, false, true), ROW_PUBLISHED, Post::Done);
    crash_at_source_content_check, SourceContentCheck => recovering(
        Checkpoint::SourceContentCheck { entry: 1 },
        |sc| {
            sc.manual(two_second_hour_shift);
        },
        at_entry1(P, false, true), ROW_PUBLISHED, Post::Done);
    crash_at_verified_append, VerifiedAppend => run_case_at(
        Checkpoint::VerifiedAppend { entry: 1 },
        at_entry1(P, false, true), ROW_PUBLISHED, Post::Done);
    crash_at_sidecar_write, SidecarWrite => run_case_at(
        Checkpoint::SidecarWrite { entry: 1 },
        at_entry1(V, false, true), ROW_VERIFIED, Post::Done);
    crash_at_index_upsert, IndexUpsert => run_case_at(
        Checkpoint::IndexUpsert { entry: 1 },
        at_entry1(V, false, true), ROW_VERIFIED, Post::Done);
    crash_at_rehash, Rehash => run_case_at(
        Checkpoint::Rehash { entry: 1 },
        at_entry1(V, false, true), ROW_VERIFIED, Post::Done);
    crash_at_record_hash, RecordHash => run_case_at(
        Checkpoint::RecordHash { entry: 1 },
        at_entry1(V, false, true), ROW_VERIFIED, Post::Done);
    crash_at_projection, Projection => run_case_at(
        Checkpoint::Projection { entry: 1 },
        at_entry1(V, false, true), ROW_VERIFIED, Post::Done);
    crash_at_membership_write, MembershipWrite => run_case_at(
        Checkpoint::MembershipWrite { entry: 1 },
        at_entry1(V, false, true), ROW_VERIFIED, Post::Done);
    crash_at_cataloged_append, CatalogedAppend => run_case_at(
        Checkpoint::CatalogedAppend { entry: 1 },
        at_entry1(V, false, true), ROW_VERIFIED, Post::Done);
    crash_at_entry_cataloged, EntryCataloged => run_case_at(
        Checkpoint::EntryCataloged { entry: 1 },
        at_entry1(C, false, true), "cataloged: nothing, unless erase is due", Post::Done);
    crash_at_failed_append, FailedAppend => scripted(
        Checkpoint::FailedAppend { entry: 1 }, partial_full,
        at_entry1(I, false, false), ROW_INTENT_NEITHER, Post::Done);
    crash_at_cancel_staging_remove, CancelStagingRemove => scripted(
        Checkpoint::CancelStagingRemove { entry: 1 }, cancel_at_staged,
        at_entry1(St, true, false), ROW_STAGED_MATCH, Post::Done);
    crash_at_cancel_append, CancelAppend => scripted(
        Checkpoint::CancelAppend, cancel_at_staged,
        at_entry1(St, false, false), ROW_STAGED_NEITHER, Post::Done);
    crash_at_erase_destination_stat, EraseDestinationStat => erasing(
        Checkpoint::EraseDestinationStat { entry: 1 }, [Er, C, C], true);
    crash_at_erase_destination_content_check, EraseDestinationContentCheck => erasing(
        Checkpoint::EraseDestinationContentCheck { entry: 1 }, [Er, C, C], true);
    crash_at_erase_source_restat, EraseSourceRestat => erasing(
        Checkpoint::EraseSourceRestat { entry: 1 }, [Er, C, C], true);
    crash_at_erase_content_check, EraseContentCheck => Case {
        at: Checkpoint::EraseContentCheck { entry: 1 },
        act: Act::RecoverErase(|sc| {
            sc.manual(two_second_hour_shift);
        }),
        pre: Pre { states: [Some(Er), Some(C), Some(C)], staging: false, dest: true, source: true },
        row: "cataloged, erase requested, eligible: the hash decides",
        post: Post::Done,
    };
    crash_at_source_quarantine, SourceQuarantine => erasing(
        Checkpoint::SourceQuarantine { entry: 1 }, [Er, C, C], true);
    crash_at_quarantine_source_restat, QuarantineSourceRestat => erasing(
        Checkpoint::QuarantineSourceRestat { entry: 1 }, [Er, C, C], false);
    crash_at_quarantine_content_check, QuarantineContentCheck => erasing(
        Checkpoint::QuarantineContentCheck { entry: 1 }, [Er, C, C], false);
    crash_at_source_unlink, SourceUnlink => erasing(
        Checkpoint::SourceUnlink { entry: 1 }, [Er, C, C], false);
    crash_at_source_parent_sync, SourceParentSync => erasing(
        Checkpoint::SourceParentSync { entry: 1 }, [Er, C, C], false);
    crash_at_erased_append, ErasedAppend => erasing(
        Checkpoint::ErasedAppend { entry: 1 }, [Er, C, C], false);
    crash_at_entry_erased, EntryErased => erasing(
        Checkpoint::EntryErased { entry: 1 }, [Er, Er, C], false);
    crash_at_zero_record_retire, ZeroRecordRetire => recovering(
        Checkpoint::ZeroRecordRetire,
        |sc| {
            fs::create_dir_all(&sc.fx.journal).unwrap();
            let path = sc.fx.journal.join("00112233445566ff.fjournal");
            fs::write(path, &encode_header()[..10]).unwrap();
        },
        Pre { states: [None; 3], staging: false, dest: false, source: true },
        "zero records: never opened, retire", Post::NoShoot);
}

#[test]
fn every_checkpoint_kind_has_a_named_case() {
    use std::collections::BTreeSet;
    let named: BTreeSet<_> = NAMED_KINDS.iter().copied().collect();
    let all: BTreeSet<_> = CheckpointKind::ALL.iter().copied().collect();
    assert_eq!(named, all);
    assert_eq!(NAMED_KINDS.len(), CheckpointKind::ALL.len());
}

/// The kinds a clean run plus erase must visit.
fn happy_kinds() -> std::collections::BTreeSet<CheckpointKind> {
    use CheckpointKind as K;
    let off_the_happy_path = [
        K::StaleStagingRemove,
        K::StagingRecheck,
        K::DestinationRecheck,
        K::MismatchStagingRemove,
        K::StagingDiscardAfterCopyFailure,
        K::StagingDiscardAfterChange,
        K::StagingDiscardAfterRenameFailure,
        K::RecoveryParentSync,
        K::MismatchKeyRead,
        K::MismatchDestRemove,
        K::MismatchParentSync,
        K::SourceContentCheck,
        K::EraseContentCheck,
        K::FailedAppend,
        K::CancelStagingRemove,
        K::CancelAppend,
        K::ZeroRecordRetire,
    ];
    K::ALL
        .iter()
        .copied()
        .filter(|k| !off_the_happy_path.contains(k))
        .collect()
}

/// One run plus erase on one importer, so `arm_nth` counts across both.
fn run_and_erase(sc: &Scene, hook: FaultHook) -> Result<(), ImportError> {
    let mut imp = sc.fx.importer().with_fault_hook(hook);
    let shoot = imp.run(&sc.plan())?;
    imp.erase(shoot).map(|_| ())
}

fn happy_trace(name: &str) -> Vec<Checkpoint> {
    let sc = Scene::new(name, true);
    let hook = FaultHook::new();
    let trace = hook.trace();
    run_and_erase(&sc, hook).unwrap();
    let t = trace.lock().unwrap().clone();
    sc.cleanup();
    t
}

#[test]
fn crash_at_every_hit_in_a_full_run_converges() {
    let hits = happy_trace("sweep-trace");
    let seen: std::collections::BTreeSet<_> = hits.iter().map(Checkpoint::kind).collect();
    assert_eq!(seen, happy_kinds());
    for (n, cp) in hits.iter().enumerate() {
        let sc = Scene::new("sweep", true);
        let hook = FaultHook::new().arm_nth(n, Fault::Crash);
        assert_eq!(
            run_and_erase(&sc, hook),
            Err(ImportError::Crashed(cp.clone())),
            "hit {n}"
        );
        converge(&sc.fx, |_, _| {});
        let post = match sc.shoot() {
            None => Post::NoShoot,
            Some(shoot) => {
                let j = ImportJournal::open(&sc.fx.journal).unwrap();
                let view = j.view(shoot).unwrap();
                match view.sealed {
                    Some(_) => Post::Done,
                    None => Post::Unsealed(view.entries.len()),
                }
            }
        };
        // Which of the three the crash point must lead to, independently of
        // what recovery produced.
        let want_sealed = hits[..n].contains(&Checkpoint::SealAppend);
        assert_eq!(matches!(post, Post::Done), want_sealed, "hit {n} {cp:?}");
        sc.check(&post);
        sc.cleanup();
    }
}

// --- full disk ---

const FULL: std::io::ErrorKind = std::io::ErrorKind::StorageFull;

fn full_disk_case(name: &str, at: Checkpoint, fault: Fault) {
    let sc = Scene::new(name, true);
    let hook = FaultHook::new().arm(at, fault);
    let mut imp = sc.fx.importer().with_fault_hook(hook);
    let shoot = imp.run(&sc.plan()).unwrap();
    assert_eq!(sc.reason(1), FailReason::DiskFull);
    assert!(no_staging_left(&sc.fx.dest));
    assert!(imp.erase(shoot).unwrap().blocked.is_some());
    drop(imp);
    converge(&sc.fx, |_, _| {});
    sc.assert_entry1_failed(FailReason::DiskFull);
    assert_eq!(fs::read(&sc.sources[1]).unwrap(), sc.originals[1]);
    assert!(!sc.dest(1).exists());
    sc.cleanup();
}

#[test]
fn full_disk_at_staging_write_fails_disk_full_and_removes_staging() {
    full_disk_case(
        "full-write",
        Checkpoint::StagingWrite { entry: 1 },
        Fault::PartialWrite(FULL),
    );
}

#[test]
fn full_disk_at_staging_flush_fails_disk_full_and_removes_staging() {
    full_disk_case(
        "full-flush",
        Checkpoint::StagingFlush { entry: 1 },
        Fault::Io(FULL),
    );
}

#[test]
fn full_disk_on_journal_append_stops_then_recovers() {
    let sc = Scene::new("full-append", true);
    let hook = FaultHook::new().arm(Checkpoint::StagedAppend { entry: 1 }, Fault::Io(FULL));
    let got = sc.run(hook);
    assert!(matches!(got, Err(ImportError::Store(_))), "{got:?}");
    assert_eq!(sc.states()[1], Some(I));
    assert_eq!(sc.states()[2], Some(I));
    converge(&sc.fx, |_, _| {});
    sc.check(&Post::Done);
    sc.cleanup();
}

#[test]
fn full_disk_at_every_checkpoint_converges() {
    let hits = happy_trace("full-trace");
    let mut seen = std::collections::BTreeSet::new();
    let mut kinds = Vec::new();
    // The entry-1 instance of each kind, or its only instance.
    for cp in hits
        .iter()
        .filter(|c| !matches!(c.entry(), Some(0) | Some(2)))
    {
        if seen.insert(cp.kind()) {
            kinds.push(cp.clone());
        }
    }
    assert_eq!(seen, happy_kinds());
    for at in kinds {
        let sc = Scene::new("full-sweep", true);
        let hook = FaultHook::new().arm(at.clone(), Fault::Io(FULL));
        match run_and_erase(&sc, hook) {
            Ok(()) | Err(ImportError::Store(_)) => {}
            Err(e) => panic!("{at:?}: {e}"),
        }
        converge(&sc.fx, |_, _| {});
        assert!(no_staging_left(&sc.fx.dest), "{at:?}");
        let states = sc.states();
        for (i, state) in states.iter().enumerate() {
            match *state {
                Some(Er) => {
                    assert!(!sc.sources[i].exists(), "{at:?}");
                    sc.assert_entry_in_library(i);
                }
                _ => assert_eq!(
                    fs::read(&sc.sources[i]).unwrap(),
                    sc.originals[i],
                    "{at:?} entry {i} lost its source"
                ),
            }
            if *state == Some(C) {
                sc.assert_entry_in_library(i);
            }
        }
        sc.cleanup();
    }
}

#[test]
fn full_disk_during_catalog_steps_records_disk_full() {
    let entry = 1;
    let steps = [
        Checkpoint::SidecarWrite { entry },
        Checkpoint::IndexUpsert { entry },
        Checkpoint::RecordHash { entry },
        Checkpoint::Projection { entry },
        Checkpoint::MembershipWrite { entry },
    ];
    for at in steps {
        let sc = Scene::new("full-catalog", true);
        let hook = FaultHook::new().arm(at.clone(), Fault::Io(FULL));
        let mut imp = sc.fx.importer().with_fault_hook(hook);
        let shoot = imp.run(&sc.plan()).unwrap();
        // The destination is already published here, and a later step also
        // leaves the row, so `assert_entry1_failed` does not apply.
        let settled = |sc: &Scene| {
            assert_eq!(sc.reason(1), FailReason::DiskFull, "{at:?}");
            let st = sc.states();
            assert_eq!(st[0], Some(C), "{at:?}");
            assert_eq!(st[2], Some(C), "{at:?}");
            assert!(!sc.eligible(), "{at:?}");
            for (s, o) in sc.sources.iter().zip(&sc.originals) {
                assert_eq!(&fs::read(s).unwrap(), o, "{at:?}");
            }
            assert!(no_staging_left(&sc.fx.dest), "{at:?}");
        };
        settled(&sc);
        let report = imp.erase(shoot).unwrap();
        assert!(report.blocked.is_some(), "{at:?}");
        assert!(report.erased.is_empty(), "{at:?}");
        drop(imp);
        converge(&sc.fx, |_, _| {});
        settled(&sc);
        sc.cleanup();
    }
}

// --- changed source ---

fn assert_changed_refused(sc: &Scene, mutated: &[u8]) {
    sc.assert_entry1_failed(FailReason::SourceChanged);
    assert!(!sc.dest(1).exists());
    assert_eq!(fs::read(&sc.sources[1]).unwrap(), mutated);
}

fn mutate_before_copy(sc: &Scene, change: fn(&Path)) -> Vec<u8> {
    let source = sc.sources[1].clone();
    let hook = FaultHook::new().observe(Box::new(move |cp| {
        if *cp == (Checkpoint::SourceStatBeforeCopy { entry: 1 }) {
            change(&source);
        }
    }));
    let trace = hook.trace();
    sc.run(hook).unwrap();
    assert!(!trace
        .lock()
        .unwrap()
        .contains(&Checkpoint::StagingCreate { entry: 1 }));
    fs::read(&sc.sources[1]).unwrap()
}

fn shift_mtime(path: &Path, by: Duration) {
    let f = fs::OpenOptions::new().write(true).open(path).unwrap();
    let t = f.metadata().unwrap().modified().unwrap();
    f.set_modified(t + by).unwrap();
}

#[test]
fn changed_source_size_refused() {
    let sc = Scene::new("changed-size", true);
    let mutated = mutate_before_copy(&sc, |p| {
        let mut b = fs::read(p).unwrap();
        b.push(7);
        fs::write(p, b).unwrap();
    });
    assert_eq!(mutated.len(), sc.originals[1].len() + 1);
    assert_changed_refused(&sc, &mutated);
    // Refused by the pre-copy stat, not by the length check after a copy.
    let records = read_journal(only_journal_file(&sc.fx)).unwrap().records;
    assert!(!records.iter().any(|r| matches!(
        r,
        Record::State {
            entry: 1,
            detail: StateDetail::Staged { .. },
            ..
        }
    )));
    converge(&sc.fx, |_, _| {});
    assert_changed_refused(&sc, &mutated);
    sc.cleanup();
}

#[test]
fn changed_source_mtime_refused() {
    let sc = Scene::new("changed-mtime", true);
    let mutated = mutate_before_copy(&sc, |p| shift_mtime(p, Duration::from_secs(10)));
    assert_eq!(mutated, sc.originals[1]);
    assert_changed_refused(&sc, &mutated);
    converge(&sc.fx, |_, _| {});
    assert_changed_refused(&sc, &mutated);
    sc.cleanup();
}

#[test]
fn changed_source_identity_refused() {
    let sc = Scene::new("changed-identity", true);
    sc.manual(|entry, id| {
        if entry == 1 {
            id.device += 1;
        }
    });
    converge(&sc.fx, |_, _| {});
    assert_changed_refused(&sc, &sc.originals[1]);
    sc.cleanup();
}

#[test]
fn changed_source_after_copy_before_verify_refused() {
    let sc = Scene::new("changed-late", true);
    let source = sc.sources[1].clone();
    let hook = FaultHook::new().observe(Box::new(move |cp| {
        if *cp == (Checkpoint::SourceRestat { entry: 1 }) {
            shift_mtime(&source, Duration::from_secs(10));
        }
    }));
    let mut imp = sc.fx.importer().with_fault_hook(hook);
    let shoot = imp.run(&sc.plan()).unwrap();
    assert!(imp.erase(shoot).unwrap().blocked.is_some());
    drop(imp);
    converge(&sc.fx, |_, _| {});
    sc.assert_entry1_failed(FailReason::SourceChanged);
    // Section 2 removes the destination only on `verify_mismatch`.
    assert_eq!(fs::read(sc.dest(1)).unwrap(), sc.originals[1]);
    sc.cleanup();
}

#[test]
fn changed_content_same_stat_on_recopy_is_source_changed() {
    let sc = Scene::new("changed-recopy", true);
    sc.crash_run(Checkpoint::Rename { entry: 1 });
    flip_byte(&sc.staging(1), 100);
    let t = fs::metadata(&sc.sources[1]).unwrap().modified().unwrap();
    flip_byte(&sc.sources[1], 100);
    let f = fs::OpenOptions::new()
        .write(true)
        .open(&sc.sources[1])
        .unwrap();
    f.set_modified(t).unwrap();
    drop(f);
    let hook = FaultHook::new();
    let trace = hook.trace();
    sc.recover(hook).unwrap();
    assert!(trace
        .lock()
        .unwrap()
        .contains(&Checkpoint::StagingDiscardAfterChange { entry: 1 }));
    let mutated = fs::read(&sc.sources[1]).unwrap();
    assert_ne!(mutated, sc.originals[1]);
    converge(&sc.fx, |_, _| {});
    assert_changed_refused(&sc, &mutated);
    sc.cleanup();
}

#[test]
fn two_second_hour_shift_same_bytes_proceeds() {
    let sc = Scene::new("hour-same", false);
    sc.manual(two_second_hour_shift);
    converge(&sc.fx, |_, _| {});
    sc.check(&Post::Done);
    sc.cleanup();
}

#[test]
fn two_second_hour_shift_different_bytes_refused() {
    // Through the recorded staged hash: the recopy differs from it.
    let sc = Scene::new("hour-diff", true);
    let shoot = sc.manual(two_second_hour_shift);
    let mut j = ImportJournal::open(&sc.fx.journal).unwrap();
    let staged = StateDetail::Staged {
        len: sc.originals[1].len() as u64,
        blake3: raw_blake3(&sc.originals[1]),
    };
    j.advance(shoot, 1, staged).unwrap();
    drop(j);
    flip_byte(&sc.sources[1], 100);
    let mutated = fs::read(&sc.sources[1]).unwrap();
    converge(&sc.fx, |_, _| {});
    assert_changed_refused(&sc, &mutated);
    sc.cleanup();

    // Through the verify step: same length, new bytes after the staged hash.
    let sc = Scene::new("hour-diff-verify", true);
    sc.manual(two_second_hour_shift);
    let source = sc.sources[1].clone();
    let hook = FaultHook::new().observe(Box::new(move |cp| {
        if *cp == (Checkpoint::SourceContentCheck { entry: 1 }) {
            flip_byte(&source, 100);
        }
    }));
    sc.recover(hook).unwrap();
    let mutated = fs::read(&sc.sources[1]).unwrap();
    converge(&sc.fx, |_, _| {});
    sc.assert_entry1_failed(FailReason::SourceChanged);
    assert_eq!(fs::read(&sc.sources[1]).unwrap(), mutated);
    sc.cleanup();
}

/// The BLAKE3 of `bytes` as the 32 raw bytes a `staged` record carries.
fn raw_blake3(bytes: &[u8]) -> [u8; 32] {
    let text = hash_bytes(bytes);
    let text = text.as_str();
    let mut out = [0u8; 32];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).unwrap();
    }
    out
}

// --- destination collision ---

#[test]
fn collision_appears_before_rename() {
    let sc = Scene::new("collide-rename", true);
    let hook = plant_at_rename(&sc, FaultHook::new());
    sc.run(hook).unwrap();
    converge(&sc.fx, |_, _| {});
    sc.check(&Post::Failed1(FailReason::DestinationCollision));
    sc.cleanup();
}

#[test]
fn collision_on_intent_recovery() {
    let sc = Scene::new("collide-intent", true);
    sc.crash_run(Checkpoint::StagingCreate { entry: 1 });
    fs::write(sc.dest(1), FOREIGN).unwrap();
    converge(&sc.fx, |_, _| {});
    sc.check(&Post::Failed1(FailReason::DestinationCollision));
    sc.cleanup();
}

/// Reaches `staged` with the staging file gone and a foreign destination.
fn staged_with_foreign_destination(sc: &Scene) {
    sc.crash_run(Checkpoint::Rename { entry: 1 });
    fs::remove_file(sc.staging(1)).unwrap();
    fs::write(sc.dest(1), FOREIGN).unwrap();
}

#[test]
fn collision_on_staged_recovery_mismatch() {
    let sc = Scene::new("collide-staged", true);
    staged_with_foreign_destination(&sc);
    converge(&sc.fx, |_, _| {});
    sc.check(&Post::Failed1(FailReason::DestinationCollision));
    sc.cleanup();
}

#[test]
fn foreign_destination_after_publish_not_removed() {
    let sc = Scene::new("collide-foreign", true);
    let (dest, tmp) = (sc.dest(1), sc.fx.dest.join("foreign.tmp"));
    let hook = FaultHook::new().observe(Box::new(move |cp| {
        if *cp == (Checkpoint::VerifyRead { entry: 1 }) {
            // A new inode, guaranteed: both files exist at once.
            fs::write(&tmp, FOREIGN).unwrap();
            fs::rename(&tmp, &dest).unwrap();
        }
    }));
    sc.run(hook).unwrap();
    converge(&sc.fx, |_, _| {});
    sc.assert_entry1_failed(FailReason::VerifyMismatch);
    assert_eq!(fs::read(sc.dest(1)).unwrap(), FOREIGN);
    sc.cleanup();
}

// --- torn journal ---

fn only_journal_file(fx: &Fx) -> PathBuf {
    let mut files = journal_bytes(&fx.journal);
    assert_eq!(files.len(), 1);
    files.remove(0).0
}

/// Cut the last frame in half. Returns the torn tail the reader must report.
fn tear_last_frame(fx: &Fx) -> TornTail {
    let path = only_journal_file(fx);
    let decoded = read_journal(&path).unwrap();
    let last = decoded.records.last().unwrap();
    let frame = encode_frame(last).len() as u64;
    let len = fs::metadata(&path).unwrap().len();
    let keep = len - frame / 2;
    let f = fs::OpenOptions::new().write(true).open(&path).unwrap();
    f.set_len(keep).unwrap();
    f.sync_all().unwrap();
    TornTail {
        offset: len - frame,
        bytes: keep - (len - frame),
    }
}

fn torn_case(append: CheckpointKind, next: Checkpoint, post: Post) {
    let sc = Scene::new("torn", true);
    let hook = FaultHook::new().arm(next.clone(), Fault::Crash);
    let hook_trace = hook.trace();
    let got = run_and_erase(&sc, hook);
    assert_eq!(got, Err(ImportError::Crashed(next)));
    assert!(
        hook_trace
            .lock()
            .unwrap()
            .iter()
            .any(|c| c.kind() == append),
        "{append:?} never ran"
    );
    let shoot = sc.shoot().unwrap();
    let before = read_journal(only_journal_file(&sc.fx)).unwrap().records;
    let torn = tear_last_frame(&sc.fx);
    {
        let j = ImportJournal::open(&sc.fx.journal).unwrap();
        assert_eq!(j.torn_tails(), vec![(shoot, torn)], "{append:?}");
        assert_eq!(j.records(shoot).unwrap(), &before[..before.len() - 1]);
    }
    converge(&sc.fx, |_, _| {});
    let after = read_journal(only_journal_file(&sc.fx)).unwrap();
    assert_eq!(after.torn, None, "{append:?}: the first append repairs");
    assert_eq!(
        after.records[..before.len() - 1],
        before[..before.len() - 1]
    );
    sc.check(&post);
    sc.cleanup();
}

#[test]
fn torn_tail_after_every_append_recovers() {
    use CheckpointKind as K;
    let cases = [
        (
            K::IntentAppend,
            Checkpoint::IntentAppend { entry: 2 },
            Post::Unsealed(1),
        ),
        (
            K::SealAppend,
            Checkpoint::SourceStatBeforeCopy { entry: 0 },
            Post::Unsealed(3),
        ),
        (K::StagedAppend, Checkpoint::Rename { entry: 1 }, Post::Done),
        (
            K::PublishedAppend,
            Checkpoint::VerifyRead { entry: 1 },
            Post::Done,
        ),
        (
            K::VerifiedAppend,
            Checkpoint::SidecarWrite { entry: 1 },
            Post::Done,
        ),
        (
            K::CatalogedAppend,
            Checkpoint::EntryCataloged { entry: 1 },
            Post::Done,
        ),
        (
            K::ErasedAppend,
            Checkpoint::EntryErased { entry: 1 },
            Post::Done,
        ),
    ];
    for (append, next, post) in cases {
        torn_case(append, next, post);
    }
    // ShootOpenAppend: its torn frame leaves zero records.
    let sc = Scene::new("torn-open", true);
    sc.crash_run(Checkpoint::SourceStatForIntent { entry: 0 });
    tear_last_frame(&sc.fx);
    converge(&sc.fx, |_, _| {});
    sc.check(&Post::NoShoot);
    sc.cleanup();
}

#[test]
fn torn_published_is_adopted() {
    let sc = Scene::new("torn-published", false);
    sc.crash_run(Checkpoint::VerifyRead { entry: 1 });
    let key = durable::file_key(&sc.dest(1)).unwrap();
    tear_last_frame(&sc.fx);
    assert_eq!(sc.states()[1], Some(St));
    converge(&sc.fx, |_, _| {});
    sc.check(&Post::Done);
    let published: Vec<_> = read_journal(only_journal_file(&sc.fx))
        .unwrap()
        .records
        .into_iter()
        .filter(|r| {
            matches!(
                r,
                Record::State {
                    entry: 1,
                    detail: StateDetail::Published { .. },
                    ..
                }
            )
        })
        .collect();
    assert_eq!(published.len(), 1);
    match &published[0] {
        Record::State {
            detail: StateDetail::Published { file_key },
            ..
        } => assert_eq!(*file_key, key),
        other => panic!("{other:?}"),
    }
    sc.cleanup();
}

#[test]
fn mid_file_corruption_is_refused_without_mutation() {
    let sc = Scene::new("corrupt", true);
    sc.finish();
    let path = only_journal_file(&sc.fx);
    // Inside the first frame's payload; more frames follow it.
    flip_byte(&path, 24);
    let before = fs::read(&path).unwrap();
    let got = ImportJournal::open(&sc.fx.journal);
    assert!(matches!(
        got,
        Err(StoreError::Journal(JournalError::Corrupt { .. }))
    ));
    assert_eq!(fs::read(&path).unwrap(), before);
    sc.cleanup();
}

// --- torn header ---

const TORN_ID: &str = "00112233445566ff";

fn torn_header_case(name: &str, bytes: &[u8], want: Option<TornTail>) {
    let sc = Scene::new(name, true);
    fs::create_dir_all(&sc.fx.journal).unwrap();
    let path = sc.fx.journal.join(format!("{TORN_ID}.fjournal"));
    fs::write(&path, bytes).unwrap();
    let shoot = ShootId::parse_hex(TORN_ID).unwrap();
    let j = ImportJournal::open(&sc.fx.journal).unwrap();
    assert!(j.records(shoot).unwrap().is_empty());
    let torn = j.torn_tails();
    assert_eq!(
        torn,
        want.map(|t| (shoot, t)).into_iter().collect::<Vec<_>>()
    );
    drop(j);
    let mut imp = sc.fx.importer();
    let report = imp.recover().unwrap();
    assert_eq!(report.retired, vec![shoot]);
    drop(imp);
    assert!(!path.exists());
    converge(&sc.fx, |imp, _| assert!(imp.journal().shoots().is_empty()));
    sc.check(&Post::NoShoot);
    sc.cleanup();
}

fn opened_frame() -> Vec<u8> {
    encode_frame(&Record::ShootOpened {
        shoot: ShootId::parse_hex(TORN_ID).unwrap(),
        root: RootId::parse("fr-0123456789abcdef").unwrap(),
        created: 1,
        erase_requested: true,
    })
}

#[test]
fn torn_header_prefix_is_retired_by_recover() {
    torn_header_case(
        "torn-prefix",
        &encode_header()[..10],
        Some(TornTail {
            offset: 0,
            bytes: 10,
        }),
    );
}

#[test]
fn torn_first_frame_is_retired_by_recover() {
    let frame = opened_frame();
    let keep = frame.len() / 2;
    let mut bytes = encode_header().to_vec();
    bytes.extend_from_slice(&frame[..keep]);
    torn_header_case(
        "torn-first",
        &bytes,
        Some(TornTail {
            offset: 16,
            bytes: keep as u64,
        }),
    );
}

#[test]
fn empty_shoot_file_is_retired_by_recover() {
    torn_header_case("torn-empty", &[], None);
}

/// Every public mutator but `retire` refuses a zero-record shoot, so the
/// store's torn-header repair in `append` cannot run through the API.
#[test]
fn torn_header_repair_is_unreachable_through_the_public_store() {
    let sc = Scene::new("torn-api", true);
    fs::create_dir_all(&sc.fx.journal).unwrap();
    let path = sc.fx.journal.join(format!("{TORN_ID}.fjournal"));
    let prefix = &encode_header()[..10];
    fs::write(&path, prefix).unwrap();
    let shoot = ShootId::parse_hex(TORN_ID).unwrap();
    let mut j = ImportJournal::open(&sc.fx.journal).unwrap();
    let st = durable::stat_source(&sc.sources[0]).unwrap();
    let id = SourceIdentity {
        path: st.path,
        len: st.len,
        mtime_secs: st.mtime_secs,
        mtime_nanos: st.mtime_nanos,
        granularity: MtimeGranularity::Fine,
        device: st.device,
    };
    assert!(j.add_intent(shoot, 0, id, sc.dest(0)).is_err());
    assert!(j.seal(shoot, 0).is_err());
    assert!(j.advance(shoot, 0, StateDetail::Verified).is_err());
    assert!(j.fail(shoot, 0, FailReason::Io, None).is_err());
    assert!(j.cancel(shoot).is_err());
    assert_eq!(fs::read(&path).unwrap(), prefix);
    sc.cleanup();
}

// --- cancellation ---

fn cancel_scene(name: &str, at: Checkpoint) -> (Scene, ShootId) {
    let sc = Scene::new(name, true);
    let shoot = sc.run(FaultHook::new().arm(at, Fault::Cancel)).unwrap();
    (sc, shoot)
}

/// Any cancelled entry blocks erase; sources stay and no staging remains.
fn assert_cancelled_shoot(sc: &Scene, shoot: ShootId) {
    let mut imp = sc.fx.importer();
    assert!(imp.erase(shoot).unwrap().blocked.is_some());
    drop(imp);
    converge(&sc.fx, |_, _| {});
    assert!(!sc.eligible());
    assert!(no_staging_left(&sc.fx.dest));
    for (s, o) in sc.sources.iter().zip(&sc.originals) {
        assert_eq!(&fs::read(s).unwrap(), o);
    }
}

use ImportState::Cancelled as X;

#[test]
fn cancel_before_first_entry() {
    let sc = Scene::new("cancel-first", true);
    let mut imp = sc.fx.importer();
    imp.cancel_flag().store(true, Ordering::SeqCst);
    let shoot = imp.run(&sc.plan()).unwrap();
    drop(imp);
    assert_eq!(sc.states(), vec![Some(X); 3]);
    assert_cancelled_shoot(&sc, shoot);
    assert_eq!(sc.states(), vec![Some(X); 3]);
    assert!(!sc.dest(0).exists());
    sc.cleanup();
}

#[test]
fn cancel_mid_shoot_keeps_cataloged() {
    let (sc, shoot) = cancel_scene("cancel-mid", Checkpoint::EntryCataloged { entry: 0 });
    assert_cancelled_shoot(&sc, shoot);
    assert_eq!(sc.states(), vec![Some(C), Some(X), Some(X)]);
    sc.assert_entry_in_library(0);
    assert!(sc.row(1).is_none());
    sc.cleanup();
}

#[test]
fn cancel_at_staged_removes_staging() {
    let (sc, shoot) = cancel_scene("cancel-staged", Checkpoint::StagedAppend { entry: 1 });
    assert!(no_staging_left(&sc.fx.dest));
    assert_cancelled_shoot(&sc, shoot);
    assert_eq!(sc.states(), vec![Some(C), Some(X), Some(X)]);
    assert!(!sc.dest(1).exists());
    sc.cleanup();
}

#[test]
fn cancel_at_published_keeps_destination() {
    let (sc, shoot) = cancel_scene("cancel-pub", Checkpoint::PublishedAppend { entry: 1 });
    assert_cancelled_shoot(&sc, shoot);
    assert_eq!(sc.states(), vec![Some(C), Some(X), Some(X)]);
    assert_eq!(fs::read(sc.dest(1)).unwrap(), sc.originals[1]);
    assert!(sc.row(1).is_none());
    sc.cleanup();
}

#[test]
fn cancel_during_catalog_finishes_the_entry() {
    let (sc, shoot) = cancel_scene("cancel-cat", Checkpoint::SidecarWrite { entry: 1 });
    assert_cancelled_shoot(&sc, shoot);
    assert_eq!(sc.states(), vec![Some(C), Some(C), Some(X)]);
    sc.assert_entry_in_library(1);
    sc.cleanup();
}

#[test]
fn cancel_is_idempotent_and_recover_leaves_it() {
    let (sc, shoot) = cancel_scene("cancel-idem", Checkpoint::StagedAppend { entry: 1 });
    let before = snapshot(&sc.fx);
    let mut imp = sc.fx.importer();
    imp.cancel(shoot).unwrap();
    assert_same(&before, &snapshot(&sc.fx), "a repeated cancel");
    let report = imp.recover().unwrap();
    assert!(report.resumed.is_empty());
    assert_same(&before, &snapshot(&sc.fx), "recover over a cancel");
    drop(imp);
    converge(&sc.fx, |_, s| assert_same(&before, s, "converge"));
    sc.cleanup();
}

#[test]
fn cancel_flag_during_recover_cancels_each_shoot_and_stays_set() {
    let sc = Scene::new("cancel-recover", true);
    sc.crash_run(Checkpoint::Rename { entry: 1 });
    sc.manual(|_, _| {});
    let mut imp = sc.fx.importer();
    let flag = imp.cancel_flag();
    flag.store(true, Ordering::SeqCst);
    let report = imp.recover().unwrap();
    assert_eq!(report.cancelled.len(), 2);
    assert!(flag.load(Ordering::SeqCst));
    assert!(no_staging_left(&sc.fx.dest));
    for shoot in imp.journal().shoots() {
        assert!(!imp.journal().erase_eligible(shoot).unwrap());
    }
    sc.cleanup();
}

// --- section 3, row by row ---

fn recovered(sc: &Scene, post: Post) {
    converge(&sc.fx, |_, _| {});
    sc.check(&post);
}

#[test]
fn recover_intent_staging_present() {
    let sc = Scene::new("r-intent-staging", false);
    sc.crash_run(Checkpoint::StagingFlush { entry: 1 });
    assert!(exists_quiet(&sc.staging(1)));
    recovered(&sc, Post::Done);
    sc.cleanup();
}

#[test]
fn recover_intent_destination_present() {
    let sc = Scene::new("r-intent-dest", false);
    sc.crash_run(Checkpoint::SourceOpen { entry: 1 });
    fs::write(sc.dest(1), FOREIGN).unwrap();
    recovered(&sc, Post::Failed1(FailReason::DestinationCollision));
    sc.cleanup();
}

#[test]
fn recover_intent_neither() {
    let sc = Scene::new("r-intent-neither", false);
    sc.crash_run(Checkpoint::SourceOpen { entry: 1 });
    recovered(&sc, Post::Done);
    sc.cleanup();
}

#[test]
fn recover_staged_staging_match() {
    let sc = Scene::new("r-staged-match", false);
    sc.crash_run(Checkpoint::Rename { entry: 1 });
    recovered(&sc, Post::Done);
    sc.cleanup();
}

fn staged_records(sc: &Scene, entry: u32) -> usize {
    read_journal(only_journal_file(&sc.fx))
        .unwrap()
        .records
        .iter()
        .filter(|r| {
            matches!(r, Record::State { entry: e, detail: StateDetail::Staged { .. }, .. }
                if *e == entry)
        })
        .count()
}

#[test]
fn recover_staged_staging_mismatch_identical_recopy() {
    let sc = Scene::new("r-staged-recopy", false);
    sc.crash_run(Checkpoint::Rename { entry: 1 });
    flip_byte(&sc.staging(1), 100);
    // Stop just after the recopy: latest stays `staged`, nothing appended.
    let at = Checkpoint::Rename { entry: 1 };
    assert_eq!(
        sc.recover(FaultHook::new().arm(at.clone(), Fault::Crash)),
        Err(ImportError::Crashed(at))
    );
    assert_eq!(sc.states()[1], Some(St));
    assert_eq!(staged_records(&sc, 1), 1);
    recovered(&sc, Post::Done);
    assert_eq!(staged_records(&sc, 1), 1);
    sc.cleanup();
}

#[test]
fn recover_staged_staging_mismatch_different_is_source_changed() {
    let sc = Scene::new("r-staged-diff", false);
    sc.crash_run(Checkpoint::Rename { entry: 1 });
    flip_byte(&sc.staging(1), 100);
    let t = fs::metadata(&sc.sources[1]).unwrap().modified().unwrap();
    flip_byte(&sc.sources[1], 200);
    let f = fs::OpenOptions::new()
        .write(true)
        .open(&sc.sources[1])
        .unwrap();
    f.set_modified(t).unwrap();
    drop(f);
    recovered(&sc, Post::Failed1(FailReason::SourceChanged));
    sc.cleanup();
}

#[test]
fn recover_staged_absent_dest_match_adopts() {
    let sc = Scene::new("r-staged-adopt", false);
    sc.crash_run(Checkpoint::DestParentSync { entry: 1 });
    let key = durable::file_key(&sc.dest(1)).unwrap();
    recovered(&sc, Post::Done);
    assert_eq!(durable::file_key(&sc.dest(1)).unwrap(), key);
    sc.cleanup();
}

#[test]
fn recover_staged_absent_dest_mismatch_collides() {
    let sc = Scene::new("r-staged-collide", false);
    staged_with_foreign_destination(&sc);
    recovered(&sc, Post::Failed1(FailReason::DestinationCollision));
    sc.cleanup();
}

#[test]
fn recover_staged_neither_recopies() {
    let sc = Scene::new("r-staged-neither", false);
    sc.crash_run(Checkpoint::Rename { entry: 1 });
    fs::remove_file(sc.staging(1)).unwrap();
    recovered(&sc, Post::Done);
    assert_eq!(staged_records(&sc, 1), 1);
    sc.cleanup();
}

#[test]
fn recover_published_dest_present() {
    let sc = Scene::new("r-pub-present", false);
    sc.crash_run(Checkpoint::VerifyRead { entry: 1 });
    recovered(&sc, Post::Done);
    sc.cleanup();
}

#[test]
fn recover_published_dest_absent_is_failed_io() {
    let sc = Scene::new("r-pub-absent", false);
    sc.crash_run(Checkpoint::VerifyRead { entry: 1 });
    fs::remove_file(sc.dest(1)).unwrap();
    recovered(&sc, Post::Failed1(FailReason::Io));
    sc.cleanup();
}

#[test]
fn recover_verified_catalogs() {
    let sc = Scene::new("r-verified", false);
    sc.crash_run(Checkpoint::SidecarWrite { entry: 1 });
    recovered(&sc, Post::Done);
    sc.cleanup();
}

#[test]
fn recover_cataloged_source_present_no_erase() {
    let sc = Scene::new("r-cat-present", false);
    sc.finish();
    let before = snapshot(&sc.fx);
    converge(&sc.fx, |_, s| assert_same(&before, s, "recover"));
    sc.check(&Post::Done);
    sc.cleanup();
}

#[test]
fn recover_cataloged_source_absent_reports_source_missing() {
    let sc = Scene::new("r-cat-absent", false);
    let shoot = sc.finish();
    fs::remove_file(&sc.sources[1]).unwrap();
    let before = snapshot(&sc.fx);
    let mut imp = sc.fx.importer();
    let report = imp.recover().unwrap();
    assert_eq!(report.source_missing, vec![(shoot, 1)]);
    assert!(report.erased.is_empty());
    drop(imp);
    converge(&sc.fx, |_, s| assert_same(&before, s, "recover"));
    assert_eq!(sc.states(), vec![Some(C); 3]);
    sc.cleanup();
}

#[test]
fn recover_cataloged_source_absent_erase_eligible_appends_erased() {
    let sc = Scene::new("r-cat-absent-erase", true);
    sc.finish();
    fs::remove_file(&sc.sources[1]).unwrap();
    recovered(&sc, Post::Done);
    sc.cleanup();
}

#[test]
fn recover_terminal_is_untouched() {
    let sc = Scene::new("r-terminal", true);
    let shoot = sc.finish();
    sc.fx.importer().erase(shoot).unwrap();
    let before = snapshot(&sc.fx);
    let mut imp = sc.fx.importer();
    let report = imp.recover().unwrap();
    assert!(report.resumed.is_empty() && report.erased.iter().all(|(_, r)| r.erased.is_empty()));
    drop(imp);
    converge(&sc.fx, |_, s| assert_same(&before, s, "recover"));
    sc.cleanup();
}

#[test]
fn recover_stale_staging_remove_failure() {
    let sc = Scene::new("r-stale-fail", false);
    sc.crash_run(Checkpoint::StagingFlush { entry: 1 });
    let hook = FaultHook::new().arm(
        Checkpoint::StaleStagingRemove { entry: 1 },
        Fault::Io(std::io::ErrorKind::PermissionDenied),
    );
    sc.recover(hook).unwrap();
    assert_eq!(sc.reason(1), FailReason::Io);
    // A terminal entry is left alone, so this staging file stays: reported.
    assert!(exists_quiet(&sc.staging(1)));
    let before = snapshot(&sc.fx);
    converge(&sc.fx, |_, s| assert_same(&before, s, "recover"));
    sc.cleanup();
}

#[test]
fn recover_failed_unlink_leaves_cataloged() {
    let sc = Scene::new("r-unlink-fail", true);
    let shoot = sc.finish();
    let hook = FaultHook::new().arm(
        Checkpoint::SourceUnlink { entry: 1 },
        Fault::Io(std::io::ErrorKind::PermissionDenied),
    );
    let mut imp = sc.fx.importer().with_fault_hook(hook);
    let report = imp.erase(shoot).unwrap();
    assert_eq!(report.erased, vec![0, 2]);
    assert_eq!(report.failed.len(), 1);
    assert_eq!(report.failed[0].0, 1);
    drop(imp);
    assert_eq!(sc.states(), vec![Some(Er), Some(C), Some(Er)]);
    assert!(!sc.sources[1].exists());
    assert_eq!(fs::read(sc.quarantine(1)).unwrap(), sc.originals[1]);
    recovered(&sc, Post::Done);
    sc.cleanup();
}

#[test]
fn recover_intent_source_missing() {
    let sc = Scene::new("r-intent-missing", false);
    sc.crash_run(Checkpoint::SourceOpen { entry: 1 });
    fs::remove_file(&sc.sources[1]).unwrap();
    converge(&sc.fx, |_, _| {});
    assert_eq!(sc.reason(1), FailReason::SourceMissing);
    assert!(!sc.dest(1).exists());
    assert!(sc.row(1).is_none());
    assert!(no_staging_left(&sc.fx.dest));
    assert!(!sc.eligible());
    sc.assert_entry_in_library(0);
    sc.assert_entry_in_library(2);
    sc.cleanup();
}

/// The pre-copy stat precedes the open, so only a fault reaches this branch.
#[test]
fn source_open_not_found_is_source_missing() {
    let sc = Scene::new("open-missing", true);
    let hook = FaultHook::new().arm(
        Checkpoint::SourceOpen { entry: 1 },
        Fault::Io(std::io::ErrorKind::NotFound),
    );
    sc.run(hook).unwrap();
    converge(&sc.fx, |_, _| {});
    sc.assert_entry1_failed(FailReason::SourceMissing);
    assert!(!sc.dest(1).exists());
    sc.cleanup();
}

#[test]
fn source_gone_before_verify_is_source_missing() {
    let sc = Scene::new("verify-missing", false);
    let source = sc.sources[1].clone();
    let hook = FaultHook::new().observe(Box::new(move |cp| {
        if *cp == (Checkpoint::SourceRestat { entry: 1 }) {
            fs::remove_file(&source).unwrap();
        }
    }));
    sc.run(hook).unwrap();
    converge(&sc.fx, |_, _| {});
    assert_eq!(sc.reason(1), FailReason::SourceMissing);
    // Section 2 removes the destination only on `verify_mismatch`.
    assert_eq!(fs::read(sc.dest(1)).unwrap(), sc.originals[1]);
    assert!(sc.row(1).is_none());
    assert!(!sc.eligible());
    sc.assert_entry_in_library(0);
    sc.assert_entry_in_library(2);
    sc.cleanup();
}

// --- erase re-check ---

const REPLACEMENT: &[u8] = b"a different file, written after the shoot was cataloged";

fn same_length_replacement(original: &[u8]) -> Vec<u8> {
    original.iter().map(|b| b ^ 0xff).collect()
}

/// Write `bytes` over `path` and put the mtime back to `mtime`.
fn replace_keeping_mtime(path: &Path, bytes: &[u8], mtime: std::time::SystemTime) {
    fs::write(path, bytes).unwrap();
    let f = fs::OpenOptions::new().write(true).open(path).unwrap();
    f.set_modified(mtime).unwrap();
}

/// Entry 1 refused and its replacement in place; entries 0 and 2 erased; the
/// library holds all three.
fn assert_refused_entry1(sc: &Scene, replacement: &[u8]) {
    assert_eq!(sc.reason(1), FailReason::EraseSourceChanged);
    assert_eq!(fs::read(&sc.sources[1]).unwrap(), replacement);
    let st = sc.states();
    assert_eq!((st[0], st[2]), (Some(Er), Some(Er)));
    assert!(!sc.sources[0].exists());
    assert!(!sc.sources[2].exists());
    for i in 0..3 {
        sc.assert_entry_in_library(i);
    }
    assert!(!sc.eligible());
}

fn has_failed_record(sc: &Scene) -> bool {
    read_journal(only_journal_file(&sc.fx))
        .unwrap()
        .records
        .iter()
        .any(|r| {
            matches!(
                r,
                Record::State {
                    detail: StateDetail::Failed { .. },
                    ..
                }
            )
        })
}

/// Rewrite one recorded source device while preserving valid journal framing.
fn rewrite_recorded_device(sc: &Scene, entry: u32) {
    let path = only_journal_file(&sc.fx);
    let mut decoded = read_journal(&path).unwrap();
    for record in &mut decoded.records {
        if let Record::Intent {
            entry: found,
            source,
            ..
        } = record
        {
            if *found == entry {
                source.device ^= 1 << 63;
            }
        }
    }
    let mut bytes = encode_header().to_vec();
    for record in &decoded.records {
        bytes.extend(encode_frame(record));
    }
    fs::write(&path, bytes).unwrap();
    // Windows refuses a flush on a handle without write access.
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .sync_all()
        .unwrap();
}

fn erase_refusal_case(name: &str, replace: fn(&Scene) -> Vec<u8>) {
    let sc = Scene::new(name, true);
    let shoot = sc.finish();
    let replacement = replace(&sc);
    let report = sc.fx.importer().erase(shoot).unwrap();
    assert_eq!(report.blocked, None);
    assert_eq!(report.refused, vec![1]);
    assert_eq!(report.erased, vec![0, 2]);
    assert!(report.failed.is_empty());
    assert_refused_entry1(&sc, &replacement);
    sc.cleanup();
}

#[test]
fn erase_refuses_a_replaced_source_and_processes_the_others() {
    erase_refusal_case("erase-replaced", |sc| {
        assert_ne!(REPLACEMENT.len(), sc.originals[1].len());
        fs::write(&sc.sources[1], REPLACEMENT).unwrap();
        REPLACEMENT.to_vec()
    });
}

#[test]
fn erase_refuses_a_same_length_replacement_with_a_new_mtime() {
    erase_refusal_case("erase-same-length", |sc| {
        let recorded = fs::metadata(&sc.sources[1]).unwrap().modified().unwrap();
        let bytes = same_length_replacement(&sc.originals[1]);
        replace_keeping_mtime(&sc.sources[1], &bytes, recorded + Duration::from_secs(10));
        bytes
    });
}

#[test]
fn erase_of_an_unchanged_source_still_erases() {
    let sc = Scene::new("erase-unchanged", true);
    let shoot = sc.finish();
    let report = sc.fx.importer().erase(shoot).unwrap();
    assert_eq!(report.erased, vec![0, 1, 2]);
    assert!(report.refused.is_empty());
    assert!(report.failed.is_empty());
    sc.check(&Post::Done);
    sc.cleanup();
}

fn assert_destination_refusal(
    sc: &Scene,
    reason: FailReason,
    report: &fotella_app::import::EraseReport,
) {
    assert_eq!(report.erased, vec![0, 2]);
    assert_eq!(report.refused, vec![1]);
    assert!(report.failed.is_empty());
    assert_eq!(sc.reason(1), reason);
    assert_eq!(fs::read(&sc.sources[1]).unwrap(), sc.originals[1]);
    assert!(!sc.sources[0].exists());
    assert!(!sc.sources[2].exists());
}

#[test]
fn erase_refuses_when_destination_deleted() {
    let sc = Scene::new("erase-destination-deleted", true);
    let shoot = sc.finish();
    fs::remove_file(sc.dest(1)).unwrap();
    let report = sc.fx.importer().erase(shoot).unwrap();
    assert_destination_refusal(&sc, FailReason::EraseDestinationMissing, &report);
    sc.cleanup();
}

#[test]
fn erase_refuses_when_destination_truncated() {
    let sc = Scene::new("erase-destination-truncated", true);
    let shoot = sc.finish();
    fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(sc.dest(1))
        .unwrap();
    let report = sc.fx.importer().erase(shoot).unwrap();
    assert_destination_refusal(&sc, FailReason::EraseDestinationChanged, &report);
    sc.cleanup();
}

#[test]
fn erase_refuses_when_destination_bytes_differ() {
    let sc = Scene::new("erase-destination-different", true);
    let shoot = sc.finish();
    fs::write(sc.dest(1), same_length_replacement(&sc.originals[1])).unwrap();
    let report = sc.fx.importer().erase(shoot).unwrap();
    assert_destination_refusal(&sc, FailReason::EraseDestinationChanged, &report);
    sc.cleanup();
}

#[test]
fn erase_leaves_source_when_destination_unreadable() {
    let sc = Scene::new("erase-destination-unreadable", true);
    let shoot = sc.finish();
    let hook = FaultHook::new().arm(
        Checkpoint::EraseDestinationContentCheck { entry: 1 },
        Fault::Io(std::io::ErrorKind::PermissionDenied),
    );
    let report = sc.fx.importer().with_fault_hook(hook).erase(shoot).unwrap();
    assert_eq!(report.erased, vec![0, 2]);
    assert!(report.refused.is_empty());
    assert_eq!(report.failed.len(), 1);
    assert_eq!(report.failed[0].0, 1);
    assert!(report.failed[0].1.contains("cannot read erase destination"));
    assert_eq!(sc.detail(1).state(), ImportState::Cataloged);
    assert_eq!(fs::read(&sc.sources[1]).unwrap(), sc.originals[1]);
    assert!(!has_failed_record(&sc));
    sc.cleanup();
}

#[test]
fn erase_source_swapped_between_compare_and_quarantine_is_not_deleted() {
    let sc = Scene::new("erase-source-swap", true);
    let shoot = sc.finish();
    let source = sc.sources[1].clone();
    let hook = FaultHook::new().observe(Box::new(move |checkpoint| {
        if *checkpoint == (Checkpoint::SourceQuarantine { entry: 1 }) {
            fs::write(&source, REPLACEMENT).unwrap();
        }
    }));
    let report = sc.fx.importer().with_fault_hook(hook).erase(shoot).unwrap();
    assert_eq!(report.erased, vec![0, 2]);
    assert_eq!(report.refused, vec![1]);
    assert!(report.failed.is_empty());
    assert_eq!(sc.reason(1), FailReason::EraseSourceChanged);
    assert_eq!(fs::read(&sc.sources[1]).unwrap(), REPLACEMENT);
    assert!(!sc.quarantine(1).exists());
    sc.cleanup();
}

#[test]
fn erase_crash_after_quarantine_keeps_both_copies_recoverable() {
    let sc = Scene::new("erase-quarantine-crash-copies", true);
    let shoot = sc.finish();
    let at = Checkpoint::QuarantineSourceRestat { entry: 1 };
    let got = sc
        .fx
        .importer()
        .with_fault_hook(FaultHook::new().arm(at.clone(), Fault::Crash))
        .erase(shoot);
    assert_eq!(got, Err(ImportError::Crashed(at)));
    assert!(!sc.sources[1].exists());
    assert_eq!(fs::read(sc.quarantine(1)).unwrap(), sc.originals[1]);
    assert_eq!(fs::read(sc.dest(1)).unwrap(), sc.originals[1]);
    recovered(&sc, Post::Done);
    sc.cleanup();
}

#[test]
fn erase_after_destination_renamed_finds_it_and_proceeds() {
    let sc = Scene::new("erase-destination-renamed", true);
    let shoot = sc.finish();
    let old = sc.dest(1);
    let renamed = sc.fx.dest.join("renamed-b.jpg");
    fs::rename(&old, &renamed).unwrap();
    let mut index = CatalogIndex::open(&sc.fx.db).unwrap();
    assert!(index.move_path(&old, &renamed).unwrap());
    drop(index);
    let report = sc.fx.importer().erase(shoot).unwrap();
    assert_eq!(report.erased, vec![0, 1, 2]);
    assert!(report.refused.is_empty());
    assert!(report.failed.is_empty());
    assert_eq!(fs::read(renamed).unwrap(), sc.originals[1]);
    assert!(sc.sources.iter().all(|source| !source.exists()));
    sc.cleanup();
}

#[test]
fn erase_crash_after_quarantine_recover_finds_deterministic_name() {
    let sc = Scene::new("erase-quarantine-crash-name", true);
    let shoot = sc.finish();
    let at = Checkpoint::SourceUnlink { entry: 1 };
    let got = sc
        .fx
        .importer()
        .with_fault_hook(FaultHook::new().arm(at.clone(), Fault::Crash))
        .erase(shoot);
    assert_eq!(got, Err(ImportError::Crashed(at)));
    let quarantine = sc.quarantine(1);
    let expected = sc.sources[1].with_file_name(format!("{}.fotella-erase-{shoot}-1", NAMES[1]));
    assert_eq!(quarantine, expected);
    assert_eq!(fs::read(&quarantine).unwrap(), sc.originals[1]);
    let mut recovered = sc.fx.importer();
    recovered.recover().unwrap();
    drop(recovered);
    assert!(!quarantine.exists());
    assert_eq!(sc.detail(1), StateDetail::Erased);
    sc.cleanup();
}

#[test]
fn erase_on_exfat_volume_quarantines_and_unlinks() {
    // The skip is cfg-split so no `return` ends the body on a non-macOS
    // target, where clippy::needless_return fires under -D warnings.
    #[cfg(not(target_os = "macos"))]
    println!("NOT RUN erase_on_exfat_volume_quarantines_and_unlinks: needs macOS hdiutil");
    #[cfg(target_os = "macos")]
    {
        if !Path::new("/usr/bin/hdiutil").is_file() {
            println!("NOT RUN erase_on_exfat_volume_quarantines_and_unlinks: needs macOS hdiutil");
            return;
        }
        let fx = Fx::new("erase-exfat");
        let image = fx.base.join("erase-exfat.dmg");
        let mount = fx.base.join("erase-exfat-mount");
        fs::create_dir_all(&mount).unwrap();
        let made = Command::new("/usr/bin/hdiutil")
            .args([
                "create", "-size", "20m", "-fs", "ExFAT", "-volname", "FOTERASE",
            ])
            .arg(&image)
            .output();
        let made = match made {
            Ok(output) if output.status.success() => output,
            Ok(output) => {
                println!(
                    "NOT RUN erase_on_exfat_volume_quarantines_and_unlinks: hdiutil create exited {}: {}",
                    output.status,
                    String::from_utf8_lossy(&output.stderr).trim()
                );
                fx.cleanup();
                return;
            }
            Err(error) => {
                println!(
                    "NOT RUN erase_on_exfat_volume_quarantines_and_unlinks: hdiutil create failed: {error}"
                );
                fx.cleanup();
                return;
            }
        };
        assert!(made.status.success());
        let attached = Command::new("/usr/bin/hdiutil")
            .args(["attach", "-nobrowse", "-mountpoint"])
            .arg(&mount)
            .arg(&image)
            .output();
        match attached {
            Ok(output) if output.status.success() => {}
            Ok(output) => {
                println!(
                    "NOT RUN erase_on_exfat_volume_quarantines_and_unlinks: hdiutil attach exited {}: {}",
                    output.status,
                    String::from_utf8_lossy(&output.stderr).trim()
                );
                fx.cleanup();
                return;
            }
            Err(error) => {
                println!(
                    "NOT RUN erase_on_exfat_volume_quarantines_and_unlinks: hdiutil attach failed: {error}"
                );
                fx.cleanup();
                return;
            }
        }
        let mounted = MountedExfat(mount.clone());
        let source = fixtures::write_photo(&mount, "exfat.jpg").unwrap();
        let original = fs::read(&source).unwrap();
        let mut importer = fx.importer();
        let shoot = importer.run(&fx.plan(vec![source.clone()])).unwrap();
        let report = importer.erase(shoot).unwrap();
        assert_eq!(report.erased, vec![0]);
        assert!(report.refused.is_empty());
        assert!(report.failed.is_empty());
        assert!(!source.exists());
        assert_eq!(fs::read(fx.dest.join("exfat.jpg")).unwrap(), original);
        assert!(fs::read_dir(&mount).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .contains(".fotella-erase-")
        }));
        drop(importer);
        drop(mounted);
        fx.cleanup();
    }
}

#[test]
fn erase_after_a_device_identity_change_uses_the_content_check() {
    let sc = Scene::new("erase-remounted-device", true);
    let shoot = sc.finish();
    rewrite_recorded_device(&sc, 1);

    let report = sc.fx.importer().erase(shoot).unwrap();
    assert_eq!(report.erased, vec![0, 1, 2]);
    assert!(report.failed.is_empty());
    assert!(report.refused.is_empty());
    assert!(report.notices().is_empty());
    assert!(sc.sources.iter().all(|source| !source.exists()));
    sc.cleanup();
}

#[test]
fn erase_after_a_device_identity_change_still_refuses_different_bytes() {
    let sc = Scene::new("erase-remounted-device-changed", true);
    let shoot = sc.finish();
    rewrite_recorded_device(&sc, 1);
    let mtime = fs::metadata(&sc.sources[1]).unwrap().modified().unwrap();
    let replacement = same_length_replacement(&sc.originals[1]);
    replace_keeping_mtime(&sc.sources[1], &replacement, mtime);

    let report = sc.fx.importer().erase(shoot).unwrap();
    assert_eq!(report.erased, vec![0, 2]);
    assert_eq!(report.refused, vec![1]);
    assert!(report.failed.is_empty());
    let notices = report.notices();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].entry, 1);
    assert_eq!(notices[0].kind, EraseNoticeKind::SourceChanged);
    assert!(notices[0]
        .message
        .contains("differs from what was imported"));
    assert_refused_entry1(&sc, &replacement);
    sc.cleanup();
}

#[test]
fn deferred_erase_through_recovery_keeps_the_replacement() {
    let sc = Scene::new("erase-deferred", true);
    sc.finish();
    fs::write(&sc.sources[1], REPLACEMENT).unwrap();
    let mut imp = sc.fx.importer();
    let report = imp.recover().unwrap();
    assert_eq!(report.erased.len(), 1);
    assert_eq!(report.erased[0].1.refused, vec![1]);
    drop(imp);
    assert_refused_entry1(&sc, REPLACEMENT);
    let settled = snapshot(&sc.fx);
    converge(&sc.fx, |_, s| assert_same(&settled, s, "recover"));
    assert_refused_entry1(&sc, REPLACEMENT);
    sc.cleanup();
}

/// `erase` and then `recover` under a recording hook; no entry may be examined.
fn assert_not_reexamined(sc: &Scene, shoot: ShootId) {
    let hook = FaultHook::new();
    let trace = hook.trace();
    let mut imp = sc.fx.importer().with_fault_hook(hook);
    imp.erase(shoot).unwrap();
    imp.recover().unwrap();
    let steps = trace.lock().unwrap().clone();
    assert!(
        !steps.iter().any(|c| matches!(
            c.kind(),
            CheckpointKind::EraseSourceRestat | CheckpointKind::SourceUnlink
        )),
        "{steps:?}"
    );
}

#[test]
fn erase_does_not_reexamine_an_entry_past_erase() {
    // An entry already `erased`.
    let sc = Scene::new("erase-past-erased", true);
    let shoot = sc.finish();
    sc.fx.importer().erase(shoot).unwrap();
    fs::write(&sc.sources[1], REPLACEMENT).unwrap();
    assert_not_reexamined(&sc, shoot);
    assert_eq!(fs::read(&sc.sources[1]).unwrap(), REPLACEMENT);
    assert_eq!(sc.detail(1), StateDetail::Erased);
    sc.cleanup();

    // An entry already `failed(erase_source_changed)`.
    let sc = Scene::new("erase-past-failed", true);
    let shoot = sc.finish();
    fs::write(&sc.sources[1], REPLACEMENT).unwrap();
    sc.fx.importer().erase(shoot).unwrap();
    assert_refused_entry1(&sc, REPLACEMENT);
    let settled = snapshot(&sc.fx);
    assert_not_reexamined(&sc, shoot);
    assert_same(&settled, &snapshot(&sc.fx), "a later pass");
    sc.cleanup();
}

/// A hour-shift shoot, cataloged, stopped just before its first erase step.
fn hour_shifted_cataloged(name: &str) -> Scene {
    let sc = Scene::new(name, true);
    sc.manual(two_second_hour_shift);
    let at = Checkpoint::EraseSourceRestat { entry: 0 };
    assert_eq!(
        sc.recover(FaultHook::new().arm(at.clone(), Fault::Crash)),
        Err(ImportError::Crashed(at))
    );
    assert_eq!(sc.states(), vec![Some(C); 3]);
    sc
}

#[test]
fn erase_after_an_hour_shift_with_the_same_content_still_erases() {
    let sc = hour_shifted_cataloged("erase-hour-same");
    let hook = FaultHook::new();
    let trace = hook.trace();
    sc.recover(hook).unwrap();
    assert!(trace
        .lock()
        .unwrap()
        .contains(&Checkpoint::EraseContentCheck { entry: 1 }));
    assert_eq!(sc.states(), vec![Some(Er); 3]);
    recovered(&sc, Post::Done);
    sc.cleanup();
}

#[test]
fn erase_after_an_hour_shift_with_different_content_refuses() {
    let sc = hour_shifted_cataloged("erase-hour-diff");
    let mtime = fs::metadata(&sc.sources[1]).unwrap().modified().unwrap();
    let bytes = same_length_replacement(&sc.originals[1]);
    replace_keeping_mtime(&sc.sources[1], &bytes, mtime);
    let hook = FaultHook::new();
    let trace = hook.trace();
    sc.recover(hook).unwrap();
    assert!(trace
        .lock()
        .unwrap()
        .contains(&Checkpoint::EraseContentCheck { entry: 1 }));
    assert_refused_entry1(&sc, &bytes);
    let settled = snapshot(&sc.fx);
    converge(&sc.fx, |_, s| assert_same(&settled, s, "recover"));
    sc.cleanup();
}

#[test]
fn erase_stat_failure_stays_cataloged() {
    let sc = Scene::new("erase-stat-fail", true);
    let shoot = sc.finish();
    let hook = FaultHook::new().arm(
        Checkpoint::EraseSourceRestat { entry: 1 },
        Fault::Io(std::io::ErrorKind::PermissionDenied),
    );
    let report = sc.fx.importer().with_fault_hook(hook).erase(shoot).unwrap();
    assert_eq!(report.erased, vec![0, 2]);
    assert!(report.refused.is_empty());
    assert_eq!(report.failed.len(), 1);
    assert_eq!(report.failed[0].0, 1);
    assert!(report.failed[0].1.starts_with("cannot stat source: "));
    assert_eq!(sc.states(), vec![Some(Er), Some(C), Some(Er)]);
    assert_eq!(fs::read(&sc.sources[1]).unwrap(), sc.originals[1]);
    assert!(!has_failed_record(&sc));
    sc.cleanup();
}

#[test]
fn erase_content_read_failure_stays_cataloged() {
    let sc = hour_shifted_cataloged("erase-read-fail");
    let hook = FaultHook::new().arm(
        Checkpoint::EraseContentCheck { entry: 1 },
        Fault::Io(std::io::ErrorKind::PermissionDenied),
    );
    let mut imp = sc.fx.importer().with_fault_hook(hook);
    let report = imp.recover().unwrap();
    let (_, erased) = &report.erased[0];
    assert_eq!(erased.erased, vec![0, 2]);
    assert!(erased.refused.is_empty());
    assert_eq!(erased.failed.len(), 1);
    assert_eq!(erased.failed[0].0, 1);
    let notices = erased.notices();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].kind, EraseNoticeKind::CouldNotConfirm);
    assert!(notices[0].message.contains("could not be confirmed"));
    drop(imp);
    assert_eq!(sc.states(), vec![Some(Er), Some(C), Some(Er)]);
    assert_eq!(fs::read(&sc.sources[1]).unwrap(), sc.originals[1]);
    assert!(!has_failed_record(&sc));
    sc.cleanup();
}

#[test]
fn crash_at_failed_append_on_erase_refusal() {
    let sc = Scene::new("erase-refusal-crash", true);
    let shoot = sc.finish();
    fs::write(&sc.sources[1], REPLACEMENT).unwrap();
    let at = Checkpoint::FailedAppend { entry: 1 };
    let hook = FaultHook::new().arm(at.clone(), Fault::Crash);
    let got = sc.fx.importer().with_fault_hook(hook).erase(shoot);
    assert_eq!(got, Err(ImportError::Crashed(at)));
    assert_eq!(sc.states(), vec![Some(Er), Some(C), Some(C)]);
    assert_eq!(fs::read(&sc.sources[1]).unwrap(), REPLACEMENT);
    converge(&sc.fx, |_, _| {});
    assert_refused_entry1(&sc, REPLACEMENT);
    sc.cleanup();
}

/// Crash after entry 1 moved to quarantine, put a replacement at the source
/// path, and recover without touching the replacement.
fn crash_at_quarantine_unlink_then_replace(name: &str) {
    let sc = Scene::new(name, true);
    let shoot = sc.finish();
    let at = Checkpoint::SourceUnlink { entry: 1 };
    let hook = FaultHook::new().arm(at.clone(), Fault::Crash);
    let got = sc.fx.importer().with_fault_hook(hook).erase(shoot);
    assert_eq!(got, Err(ImportError::Crashed(at)));
    assert_eq!(sc.states(), vec![Some(Er), Some(C), Some(C)]);
    assert!(!sc.sources[1].exists());
    assert_eq!(fs::read(sc.quarantine(1)).unwrap(), sc.originals[1]);
    fs::write(&sc.sources[1], REPLACEMENT).unwrap();
    converge(&sc.fx, |_, _| {});
    assert_eq!(fs::read(&sc.sources[1]).unwrap(), REPLACEMENT);
    assert!(!sc.quarantine(1).exists());
    assert_eq!(sc.detail(1), StateDetail::Erased);
    sc.cleanup();
}

#[test]
fn replacement_after_a_crash_at_the_unlink_is_left_untouched() {
    crash_at_quarantine_unlink_then_replace("erase-crash-replace-unlink");
}

#[test]
fn replacement_after_a_crash_at_the_parent_sync_is_left_untouched() {
    let sc = Scene::new("erase-crash-replace-sync", true);
    let shoot = sc.finish();
    let at = Checkpoint::SourceParentSync { entry: 1 };
    let got = sc
        .fx
        .importer()
        .with_fault_hook(FaultHook::new().arm(at.clone(), Fault::Crash))
        .erase(shoot);
    assert_eq!(got, Err(ImportError::Crashed(at)));
    assert!(!sc.sources[1].exists());
    assert!(!sc.quarantine(1).exists());
    fs::write(&sc.sources[1], REPLACEMENT).unwrap();
    converge(&sc.fx, |_, _| {});
    assert_refused_entry1(&sc, REPLACEMENT);
    sc.cleanup();
}

#[test]
fn membership_write_refuses_an_unavailable_library_root() {
    let fx = Fx::new("membership-root-unavailable");
    let sources = fx.sources(&["a.jpg"]);
    let plan = fx.plan(sources.clone());
    let mut importer = fx.importer();
    fs::remove_file(fx.root.join(fotella_catalog::ROOT_MARKER_NAME)).unwrap();

    let shoot = importer.run(&plan).unwrap();
    assert_eq!(
        importer
            .journal()
            .latest_detail(shoot, 0)
            .unwrap()
            .map(|detail| detail.state()),
        Some(ImportState::Failed),
    );
    assert_eq!(
        importer.journal().latest_detail(shoot, 0).unwrap(),
        Some(StateDetail::Failed {
            reason: FailReason::Io,
            text: Some("library membership is not committed".into()),
        })
    );
    assert!(sources[0].exists());
    assert!(fx.dest.join("a.jpg").exists());
    fx.cleanup();
}

#[test]
fn membership_write_refuses_a_root_removed_while_the_importer_is_open() {
    let fx = Fx::new("membership-root-removed");
    let sources = fx.sources(&["a.jpg"]);
    let plan = fx.plan(sources.clone());
    let mut importer = fx.importer();
    let mut library = fotella_catalog::Library::beside(&fx.db).unwrap();
    let mut index = CatalogIndex::open(&fx.db).unwrap();
    library.remove_root(&plan.root, &mut index).unwrap();

    let shoot = importer.run(&plan).unwrap();
    assert_eq!(
        importer.journal().latest_detail(shoot, 0).unwrap(),
        Some(StateDetail::Failed {
            reason: FailReason::Io,
            text: Some("library membership is not committed".into()),
        })
    );
    assert!(sources[0].exists());
    assert!(fx.dest.join("a.jpg").exists());
    fx.cleanup();
}

// Library acceptance (contract section 17). Plan ruling 1: every mutation goes
// through `AppLibrary` and every row assertion goes through its store. A restart
// drops the `AppLibrary` and opens it again on the same database path.

use fotella_app::library::AppLibrary;
use fotella_catalog::{
    AddOutcome, CancelToken, Device, DirectDevice, DirectProtocol, Discovery, DurableMetadata,
    HiddenFilter, LibraryError, LibraryRoot, LibraryScanReport, Query, RootScanResult, RootStatus,
    RootWatchState, ScanEnd, ScanOptions, ScanPhase, ScanStop, VolumeSource, WatchEvent, WatchKind,
    LIBRARY_FILE_NAME, ROOT_MARKER_NAME, SCAN_BATCH_PHOTOS,
};

fn lib_open(fx: &Fx) -> AppLibrary {
    AppLibrary::open(&fx.db).unwrap()
}

/// `n` distinct photos directly in `dir`.
fn lib_photos(dir: &Path, prefix: &str, n: usize) -> Vec<PathBuf> {
    (0..n)
        .map(|i| fixtures::write_photo(dir, &format!("{prefix}{i:04}.jpg")).unwrap())
        .collect()
}

/// Every row through the store, hidden ones too. `Query` has no limit. Sorted by
/// path, by the query's default sort.
fn lib_rows(app: &AppLibrary) -> Vec<PhotoRow> {
    app.store()
        .query(&Query {
            hidden: HiddenFilter::Include,
            ..Query::default()
        })
        .unwrap()
}

fn lib_add(app: &mut AppLibrary, path: &Path) -> LibraryRoot {
    match app.add_root(path).unwrap() {
        AddOutcome::Added(root) | AddOutcome::AlreadyPresent(root) => root,
        other => panic!("expected Added or AlreadyPresent, got {other:?}"),
    }
}

fn lib_full_scan(app: &AppLibrary) -> LibraryScanReport {
    app.scan(ScanOptions::library_default(), |_| {}).unwrap()
}

/// The end, relink count and pruned paths of the report's root at `at`.
fn lib_scanned(report: &LibraryScanReport, at: usize) -> (&ScanEnd, usize, &[String]) {
    match &report.roots[at].result {
        RootScanResult::Scanned {
            end,
            relinked,
            pruned,
        } => (end, *relinked, pruned),
        other => panic!("expected Scanned, got {other:?}"),
    }
}

/// Star `photo` through the store, so row comparisons cover a real projection.
fn lib_star(app: &AppLibrary, photo: &Path) {
    let change = DurableMetadata {
        star: Some(true),
        ..DurableMetadata::default()
    };
    app.store().write(photo, &change).unwrap();
    assert_eq!(
        app.store().photo(photo).unwrap().unwrap().star,
        Some(true),
        "the star must reach the row, or the comparisons below prove less"
    );
}

fn lib_roots_file(fx: &Fx) -> PathBuf {
    fx.db.parent().unwrap().join(LIBRARY_FILE_NAME)
}

#[test]
fn library_bounded_scan_stops_at_its_bound() {
    let fx = Fx::new("lib-bound");
    let photos = lib_photos(&fx.root, "p", 20);
    let mut app = lib_open(&fx);
    lib_add(&mut app, &fx.root);

    let bound = 10;
    let options = ScanOptions {
        max_entries: Some(bound),
        ..ScanOptions::default()
    };
    let report = app.scan(options, |_| {}).unwrap();
    let (end, relinked, pruned) = lib_scanned(&report, 0);
    assert_eq!(end.stop, ScanStop::Truncated);
    assert_eq!(end.walked, bound);
    assert_eq!(relinked, 0);
    assert!(pruned.is_empty());
    // The marker and the dest subdir may use two of the ten entries.
    assert!((8..=bound).contains(&end.photos), "{}", end.photos);
    let bounded = lib_rows(&app);
    assert_eq!(bounded.len() as u64, end.photos);

    lib_full_scan(&app);
    let full = lib_rows(&app);
    assert_eq!(full.len(), photos.len());
    for row in &bounded {
        assert!(full.contains(row), "{} changed", row.path);
    }

    // A bounded pass prunes nothing, even for a file that is gone.
    fs::remove_file(&photos[0]).unwrap();
    let options = ScanOptions {
        max_entries: Some(1),
        ..ScanOptions::default()
    };
    let report = app.scan(options, |_| {}).unwrap();
    assert!(lib_scanned(&report, 0).2.is_empty());
    assert!(app.store().photo(&photos[0]).unwrap().is_some());
    let report = lib_full_scan(&app);
    assert_eq!(lib_scanned(&report, 0).2.len(), 1);
    assert!(app.store().photo(&photos[0]).unwrap().is_none());
    fx.cleanup();
}

#[test]
fn library_cancelled_scan_converges_and_a_second_pass_changes_nothing() {
    let fx = Fx::new("lib-cancel");
    let total = SCAN_BATCH_PHOTOS * 2 + 44;
    lib_photos(&fx.root, "p", total);
    let mut app = lib_open(&fx);
    lib_add(&mut app, &fx.root);

    // A token set before the pass commits nothing.
    let early = CancelToken::new();
    early.cancel();
    let options = ScanOptions {
        cancel: Some(early),
        ..ScanOptions::library_default()
    };
    let report = app.scan(options, |_| {}).unwrap();
    let (end, _, _) = lib_scanned(&report, 0);
    assert_eq!(end.stop, ScanStop::Cancelled);
    assert_eq!(end.walked, 0);
    assert!(lib_rows(&app).is_empty());

    // Cancel from the first report that counts a commit, never on a timer.
    let token = CancelToken::new();
    let options = ScanOptions {
        cancel: Some(token.clone()),
        ..ScanOptions::library_default()
    };
    let report = app
        .scan(options, |p| {
            if p.committed > 0 {
                token.cancel();
            }
        })
        .unwrap();
    let (end, relinked, pruned) = lib_scanned(&report, 0);
    assert_eq!(end.stop, ScanStop::Cancelled);
    assert_eq!(relinked, 0);
    assert!(pruned.is_empty());
    let committed = lib_rows(&app);
    assert_eq!(
        committed.len(),
        SCAN_BATCH_PHOTOS,
        "one whole batch, and no photo beyond it"
    );
    let starred = PathBuf::from(&committed[0].path);
    lib_star(&app, &starred);
    let committed = lib_rows(&app);

    lib_full_scan(&app);
    let first = lib_rows(&app);
    assert_eq!(first.len(), total);
    for row in &committed {
        assert!(
            first.contains(row),
            "{} changed across a complete pass",
            row.path
        );
    }

    lib_full_scan(&app);
    assert_eq!(lib_rows(&app), first, "a further pass moved a row");
    fx.cleanup();
}

#[test]
fn library_multi_root_library_survives_a_restart() {
    let fx = Fx::new("lib-restart");
    let second = fx.base.join("second");
    fs::create_dir_all(&second).unwrap();
    let photos = lib_photos(&fx.root, "a", 3);
    lib_photos(&second, "b", 2);
    let mut app = lib_open(&fx);
    lib_add(&mut app, &fx.root);
    lib_add(&mut app, &second);
    lib_full_scan(&app);
    lib_star(&app, &photos[0]);
    let roots = app.roots().to_vec();
    let rows = lib_rows(&app);
    assert_eq!(rows.len(), 5);
    drop(app);

    let app = lib_open(&fx);
    assert_eq!(app.roots(), roots.as_slice());
    assert_eq!(app.roots()[0].path, fx.root);
    assert_eq!(app.roots()[1].path, second);
    for root in app.roots() {
        assert_eq!(app.status(root), RootStatus::Available);
    }
    assert_eq!(lib_rows(&app), rows);
    fx.cleanup();
}

#[test]
fn library_root_absent_on_reopen_is_reported_and_its_rows_kept() {
    let fx = Fx::new("lib-absent");
    let second = fx.base.join("second");
    fs::create_dir_all(&second).unwrap();
    let gone = lib_photos(&fx.root, "a", 3);
    lib_photos(&second, "b", 2);
    let mut app = lib_open(&fx);
    lib_add(&mut app, &fx.root);
    lib_add(&mut app, &second);
    lib_full_scan(&app);
    let rows = lib_rows(&app);
    let file = fs::read(lib_roots_file(&fx)).unwrap();
    drop(app);

    // The absent root comes first, so the other root scanning proves a later
    // root still runs.
    fs::rename(&fx.root, fx.base.join("away")).unwrap();
    let added = lib_photos(&second, "c", 1);
    let app = lib_open(&fx);
    assert_eq!(app.status(&app.roots()[0]), RootStatus::Absent);
    assert_eq!(app.status(&app.roots()[1]), RootStatus::Available);

    let report = lib_full_scan(&app);
    assert_eq!(
        report.roots[0].result,
        RootScanResult::Unavailable(RootStatus::Absent)
    );
    let (end, _, pruned) = lib_scanned(&report, 1);
    assert_eq!(end.stop, ScanStop::Complete);
    assert!(pruned.is_empty());
    assert!(app.store().photo(&added[0]).unwrap().is_some());
    for photo in &gone {
        assert!(app.store().photo(photo).unwrap().is_some());
    }
    let now = lib_rows(&app);
    assert_eq!(now.len(), rows.len() + 1);
    for row in &rows {
        assert_eq!(
            app.store().photo(Path::new(&row.path)).unwrap().as_ref(),
            Some(row),
            "{} changed in the stored index row",
            row.path
        );
    }
    assert_eq!(fs::read(lib_roots_file(&fx)).unwrap(), file);
    drop(app);
    assert_eq!(lib_open(&fx).roots().len(), 2);
    fx.cleanup();
}

#[test]
fn library_duplicate_root_is_already_present_and_writes_nothing() {
    let fx = Fx::new("lib-duplicate");
    lib_photos(&fx.root, "a", 3);
    let mut app = lib_open(&fx);
    let root = lib_add(&mut app, &fx.root);
    lib_full_scan(&app);
    let rows = lib_rows(&app);
    let file = fs::read(lib_roots_file(&fx)).unwrap();
    let marker = fs::read(fx.root.join(ROOT_MARKER_NAME)).unwrap();

    assert_eq!(
        app.add_root(&fx.root).unwrap(),
        AddOutcome::AlreadyPresent(root)
    );
    assert_eq!(fs::read(lib_roots_file(&fx)).unwrap(), file);
    assert_eq!(fs::read(fx.root.join(ROOT_MARKER_NAME)).unwrap(), marker);
    assert_eq!(app.roots().len(), 1);
    assert_eq!(lib_rows(&app), rows);
    fx.cleanup();
}

#[test]
fn library_nested_root_is_refused_both_ways() {
    let fx = Fx::new("lib-nested");
    let mut app = lib_open(&fx);
    lib_add(&mut app, &fx.root);
    let roots = app.roots().to_vec();

    match app.add_root(&fx.dest) {
        Err(LibraryError::NestedRoot { inner, outer }) => {
            assert_eq!(inner, fx.dest);
            assert_eq!(outer, fx.root);
        }
        other => panic!("expected NestedRoot for the child, got {other:?}"),
    }
    match app.add_root(&fx.base) {
        Err(LibraryError::NestedRoot { inner, outer }) => {
            assert_eq!(inner, fx.root);
            assert_eq!(outer, fx.base);
        }
        other => panic!("expected NestedRoot for the parent, got {other:?}"),
    }
    assert!(!fx.dest.join(ROOT_MARKER_NAME).exists());
    assert!(!fx.base.join(ROOT_MARKER_NAME).exists());
    assert_eq!(app.roots(), roots.as_slice());

    // A directory marked before the scan is not entered by the outer root.
    let marked = fx.root.join("marked");
    fs::create_dir_all(&marked).unwrap();
    let token = RootId::parse("fr-fedcba9876543210").unwrap();
    fs::write(marked.join(ROOT_MARKER_NAME), token.marker_contents()).unwrap();
    let inside = fixtures::write_photo(&marked, "inside.jpg").unwrap();
    let outside = fixtures::write_photo(&fx.root, "outside.jpg").unwrap();

    let report = lib_full_scan(&app);
    let (end, _, _) = lib_scanned(&report, 0);
    assert_eq!(end.stop, ScanStop::Complete);
    assert_eq!(end.nested_roots, vec![marked.clone()]);
    assert!(app.store().photo(&inside).unwrap().is_none());
    assert!(app.store().photo(&outside).unwrap().is_some());
    assert_eq!(lib_rows(&app).len(), 1);
    fx.cleanup();
}

#[test]
fn library_moved_root_rebases_rows_keeping_ids() {
    let fx = Fx::new("lib-moved");
    let photos = lib_photos(&fx.root, "a", 4);
    // One photo comes in through the importer, so its row has a real content
    // hash; a plain scan sets none.
    let imported = {
        let sources = fx.sources(&["imp.jpg"]);
        let mut imp = fx.importer();
        imp.run(&fx.plan(sources)).unwrap();
        fx.dest.join("imp.jpg")
    };
    let mut app = lib_open(&fx);
    let root = lib_add(&mut app, &fx.root);
    lib_full_scan(&app);
    lib_star(&app, &photos[0]);
    let hash_before = app
        .store()
        .photo(&imported)
        .unwrap()
        .unwrap()
        .content_hash
        .clone();
    assert!(hash_before.is_some(), "the imported row must carry a hash");
    let before = lib_rows(&app);
    assert_eq!(before.len(), photos.len() + 1);
    drop(app);

    let moved = fx.base.join("moved");
    fs::rename(&fx.root, &moved).unwrap();
    let mut app = lib_open(&fx);
    assert_eq!(app.status(&root), RootStatus::Absent);

    match app.add_root(&moved).unwrap() {
        AddOutcome::Relocated { root: row, from } => {
            assert_eq!(from, fx.root);
            assert_eq!(row.id, root.id);
            assert_eq!(row.path, moved);
        }
        other => panic!("expected Relocated, got {other:?}"),
    }
    let row = app.roots()[0].clone();
    assert_eq!(app.status(&row), RootStatus::Available);

    for old in &before {
        let old_path = PathBuf::from(&old.path);
        assert!(
            app.store().photo(&old_path).unwrap().is_none(),
            "{} still at the old path",
            old.path
        );
        let new_path = moved.join(old_path.strip_prefix(&fx.root).unwrap());
        let new = app.store().photo(&new_path).unwrap().unwrap();
        let expected = PhotoRow {
            path: new_path.to_string_lossy().into_owned(),
            ..old.clone()
        };
        assert_eq!(new, expected, "id, hash and projections must carry over");
    }
    let imported_new = moved.join(imported.strip_prefix(&fx.root).unwrap());
    let moved_hash = app
        .store()
        .photo(&imported_new)
        .unwrap()
        .unwrap()
        .content_hash;
    assert_eq!(
        moved_hash, hash_before,
        "the content hash must survive the move"
    );

    let after = lib_rows(&app);
    let report = lib_full_scan(&app);
    let (end, relinked, pruned) = lib_scanned(&report, 0);
    assert_eq!(end.stop, ScanStop::Complete);
    assert_eq!(relinked, 0);
    assert!(pruned.is_empty());
    assert_eq!(lib_rows(&app), after, "the following scan moved a row");
    fx.cleanup();
}

#[test]
fn library_spawned_scan_uses_its_own_connection_and_rows_reach_the_store() {
    let fx = Fx::new("lib-spawn");
    let photos = lib_photos(&fx.root, "a", 3);
    let mut app = lib_open(&fx);
    lib_add(&mut app, &fx.root);
    app.store()
        .write(
            &photos[0],
            &DurableMetadata {
                star: Some(true),
                ..DurableMetadata::default()
            },
        )
        .unwrap();
    let report = app
        .spawn_scan(ScanOptions::library_default())
        .join()
        .unwrap();
    assert_eq!(lib_scanned(&report, 0).0.stop, ScanStop::Complete);
    for photo in &photos {
        assert!(app.store().photo(photo).unwrap().is_some());
    }
    assert_eq!(
        app.store().photo(&photos[0]).unwrap().unwrap().star,
        Some(true)
    );
    fx.cleanup();
}

#[test]
fn library_removed_root_forgets_rows_and_keeps_files() {
    let fx = Fx::new("lib-remove");
    let photos = lib_photos(&fx.root, "a", 3);
    let mut app = lib_open(&fx);
    let root = lib_add(&mut app, &fx.root);
    lib_full_scan(&app);

    assert_eq!(app.remove_root(&root.id).unwrap().len(), photos.len());
    assert!(app.roots().is_empty());
    assert!(lib_rows(&app).is_empty());
    assert!(photos.iter().all(|p| p.exists()));
    assert!(fx.root.join(ROOT_MARKER_NAME).exists());
    drop(app);
    assert!(lib_open(&fx).roots().is_empty());
    fx.cleanup();
}

#[test]
fn library_cloned_root_is_unavailable_until_a_pick_keeps_one() {
    let fx = Fx::new("lib-clone");
    let photos = lib_photos(&fx.root, "a", 3);
    let mut app = lib_open(&fx);
    let root = lib_add(&mut app, &fx.root);
    lib_full_scan(&app);
    let before = lib_rows(&app);

    let clone = fx.base.join("clone");
    fs::create_dir_all(&clone).unwrap();
    fs::copy(fx.root.join(ROOT_MARKER_NAME), clone.join(ROOT_MARKER_NAME)).unwrap();
    for photo in &photos {
        fs::copy(photo, clone.join(photo.file_name().unwrap())).unwrap();
    }
    match app.add_root(&clone).unwrap() {
        AddOutcome::Cloned { other, .. } => assert_eq!(other, fx.root),
        other => panic!("expected Cloned, got {other:?}"),
    }
    assert!(matches!(app.status(&root), RootStatus::Cloned { .. }));
    let report = lib_full_scan(&app);
    for line in &report.roots {
        assert!(matches!(
            line.result,
            RootScanResult::Unavailable(RootStatus::Cloned { .. })
        ));
    }
    assert_eq!(lib_rows(&app), before);

    let kept = app.pick_root(&root.id, &clone).unwrap();
    assert_eq!(kept.path, clone);
    assert_eq!(app.roots().len(), 1);
    assert_eq!(app.status(&kept), RootStatus::Available);
    for old in &before {
        let name = PathBuf::from(&old.path);
        let new = app
            .store()
            .photo(&clone.join(name.file_name().unwrap()))
            .unwrap()
            .unwrap();
        assert_eq!(new.id, old.id);
        assert!(app.store().photo(&name).unwrap().is_none());
    }
    fx.cleanup();
}

#[test]
fn library_marker_lost_mid_pass_writes_nothing() {
    // Moment 1 is before the relink transaction (a rename is owed), moment 2 is
    // before the delete transaction (a deleted file is owed).
    for moment in [1, 2] {
        let fx = Fx::new(&format!("lib-marker-lost-{moment}"));
        let photos = lib_photos(&fx.root, "a", 2);
        let mut app = lib_open(&fx);
        lib_add(&mut app, &fx.root);
        lib_full_scan(&app);
        let before = lib_rows(&app);
        if moment == 1 {
            let sub = fx.root.join("sub");
            fs::create_dir_all(&sub).unwrap();
            fs::rename(&photos[0], sub.join(photos[0].file_name().unwrap())).unwrap();
        } else {
            fs::remove_file(&photos[0]).unwrap();
        }
        let marker = fx.root.join(ROOT_MARKER_NAME);
        let mut reconciles = 0;
        let report = app
            .scan(ScanOptions::library_default(), |p| {
                if p.phase == ScanPhase::Reconciling {
                    reconciles += 1;
                    if reconciles == moment {
                        fs::remove_file(&marker).unwrap();
                    }
                }
            })
            .unwrap();
        match &report.roots[0].result {
            RootScanResult::Failed(text) => assert!(text.contains("unavailable"), "{text}"),
            other => panic!("expected Failed, got {other:?}"),
        }
        for row in &before {
            assert_eq!(
                app.store().photo(Path::new(&row.path)).unwrap().as_ref(),
                Some(row),
                "moment {moment} changed the stored row for {}",
                row.path
            );
        }
        assert_eq!(
            lib_rows(&app).len(),
            before.len(),
            "moment {moment} added or removed rows"
        );
        fx.cleanup();
    }
}

#[test]
fn library_damaged_roots_file_is_refused_not_read_as_empty() {
    let fx = Fx::new("lib-damaged");
    let mut app = lib_open(&fx);
    lib_add(&mut app, &fx.root);
    drop(app);

    let mut bad = fs::read(lib_roots_file(&fx)).unwrap();
    bad[5] ^= 0x01;
    fs::write(lib_roots_file(&fx), &bad).unwrap();
    match AppLibrary::open(&fx.db) {
        Err(LibraryError::Corrupt { .. }) => {}
        Err(other) => panic!("expected Corrupt, got {other:?}"),
        Ok(_) => panic!("a damaged roots file was opened"),
    }
    assert_eq!(fs::read(lib_roots_file(&fx)).unwrap(), bad);
    fx.cleanup();
}

#[derive(Default)]
struct AcceptanceVolumes {
    mounted: Mutex<Vec<PathBuf>>,
    direct: Mutex<Vec<DirectDevice>>,
}

impl VolumeSource for AcceptanceVolumes {
    fn mounted_volumes(&self) -> std::io::Result<Vec<PathBuf>> {
        Ok(self.mounted.lock().unwrap().clone())
    }

    fn direct_devices(&self) -> std::io::Result<Vec<DirectDevice>> {
        Ok(self.direct.lock().unwrap().clone())
    }
}

#[test]
fn library_rescan_reprojects_every_durable_metadata_field() {
    let fx = Fx::new("lib-reproject");
    let photo = fixtures::write_photo(&fx.root, "metadata.jpg").unwrap();
    let mut app = lib_open(&fx);
    let root = lib_add(&mut app, &fx.root);
    lib_full_scan(&app);
    let album = app.store().create_album("Projected album", "").unwrap();
    let durable = DurableMetadata {
        star: Some(true),
        caption: Some("survives row recreation".into()),
        keywords: Some(vec!["durable".into(), "sidecar".into()]),
        hidden: Some(true),
        albums: Some(vec![album.token.clone()]),
        capture_date: Some("2026-11-04 08:09:10".into()),
        gps: Some((39.7392, -104.9903)),
    };
    app.store().write(&photo, &durable).unwrap();
    let before = app.store().photo(&photo).unwrap().unwrap();

    app.remove_root(&root.id).unwrap();
    assert!(app.store().photo(&photo).unwrap().is_none());
    lib_add(&mut app, &fx.root);
    lib_full_scan(&app);

    let after = app.store().photo(&photo).unwrap().unwrap();
    assert_eq!(after.star, before.star);
    assert_eq!(after.caption, before.caption);
    assert_eq!(after.keywords, before.keywords);
    assert_eq!(after.hidden, before.hidden);
    assert_eq!(after.albums, before.albums);
    assert_eq!(after.capture_date, before.capture_date);
    assert_eq!(after.capture_date_source, before.capture_date_source);
    assert_eq!(after.gps, before.gps);
    assert_eq!(after.star, Some(true));
    assert_eq!(after.albums, vec![album.token]);
    fx.cleanup();
}

#[test]
fn library_consumes_watcher_events_and_discovers_devices() {
    let fx = Fx::new("lib-watch-device");
    let volume = fx.base.join("camera-volume");
    let dcim = volume.join("DcIm");
    let camera_folder = dcim.join("100CANON");
    fs::create_dir_all(&camera_folder).unwrap();
    let direct = DirectDevice {
        protocol: DirectProtocol::Ptp,
        name: "Direct camera".into(),
    };
    let volumes = Arc::new(AcceptanceVolumes::default());
    *volumes.mounted.lock().unwrap() = vec![volume.clone()];
    *volumes.direct.lock().unwrap() = vec![direct.clone()];
    let mut app =
        AppLibrary::open_with_source(&fx.db, Arc::clone(&volumes) as Arc<dyn VolumeSource>)
            .unwrap();
    let root = lib_add(&mut app, &fx.root);

    let devices = app.devices().unwrap();
    assert_eq!(
        devices,
        vec![
            Device::MountedVolume {
                path: volume.clone(),
            },
            Device::Direct(direct.clone()),
        ]
    );
    assert_eq!(
        app.discover(&devices[0]).unwrap(),
        Discovery::Dcim {
            volume: volume.clone(),
            dcim,
            folders: vec![camera_folder],
        }
    );
    assert_eq!(
        app.discover(&devices[1]).unwrap(),
        Discovery::Unsupported {
            device: direct.clone(),
        }
    );

    app.start_watch(&root.id).unwrap();
    let deadline = Instant::now() + Duration::from_secs(45);
    while app.watch_state(&root.id) != Some(RootWatchState::Watching) {
        assert!(Instant::now() < deadline, "watch did not reach Watching");
        std::thread::sleep(Duration::from_millis(20));
    }
    let created = fixtures::write_photo(&fx.root, "created.jpg").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let created_event = loop {
        assert!(
            Instant::now() < deadline,
            "watch did not report the created file"
        );
        let Some(event) = app.receive_watch_event(Duration::from_millis(250)) else {
            continue;
        };
        if event.kind
            == (WatchKind::Created {
                path: created.clone(),
            })
        {
            break event;
        }
    };
    app.apply_watch_event(&created_event).unwrap();
    assert!(app.store().photo(&created).unwrap().is_some());
    assert!(app.stop_watch(&root.id));

    let created_id = app.store().photo(&created).unwrap().unwrap().id;
    fs::OpenOptions::new()
        .append(true)
        .open(&created)
        .unwrap()
        .write_all(b"changed")
        .unwrap();
    app.apply_watch_event(&WatchEvent {
        root: root.id.clone(),
        kind: WatchKind::Modified {
            path: created.clone(),
        },
    })
    .unwrap();
    assert_eq!(app.store().photo(&created).unwrap().unwrap().id, created_id);

    fs::remove_file(&created).unwrap();
    app.apply_watch_event(&WatchEvent {
        root: root.id.clone(),
        kind: WatchKind::Removed {
            path: created.clone(),
        },
    })
    .unwrap();
    assert!(app.store().photo(&created).unwrap().is_some());

    let rename_from = fixtures::write_photo(&fx.root, "old.jpg").unwrap();
    app.apply_watch_event(&WatchEvent {
        root: root.id.clone(),
        kind: WatchKind::Created {
            path: rename_from.clone(),
        },
    })
    .unwrap();
    let rename_id = app.store().photo(&rename_from).unwrap().unwrap().id;
    let rename_to = fx.root.join("new.jpg");
    fs::rename(&rename_from, &rename_to).unwrap();
    app.apply_watch_event(&WatchEvent {
        root: root.id.clone(),
        kind: WatchKind::Renamed {
            from: rename_from.clone(),
            to: rename_to.clone(),
        },
    })
    .unwrap();
    assert!(app.store().photo(&rename_from).unwrap().is_none());
    assert_eq!(
        app.store().photo(&rename_to).unwrap().unwrap().id,
        rename_id
    );

    let unpaired_from = fixtures::write_photo(&fx.root, "unpaired-from.jpg").unwrap();
    app.apply_watch_event(&WatchEvent {
        root: root.id.clone(),
        kind: WatchKind::Created {
            path: unpaired_from.clone(),
        },
    })
    .unwrap();
    fs::remove_file(&unpaired_from).unwrap();
    app.apply_watch_event(&WatchEvent {
        root: root.id.clone(),
        kind: WatchKind::RenamedFrom {
            path: unpaired_from.clone(),
        },
    })
    .unwrap();
    assert!(app.store().photo(&unpaired_from).unwrap().is_some());

    let unpaired_to = fixtures::write_photo(&fx.root, "unpaired-to.jpg").unwrap();
    app.apply_watch_event(&WatchEvent {
        root: root.id.clone(),
        kind: WatchKind::RenamedTo {
            path: unpaired_to.clone(),
        },
    })
    .unwrap();
    assert!(app.store().photo(&unpaired_to).unwrap().is_some());

    let second = fx.base.join("second-root");
    fs::create_dir_all(&second).unwrap();
    let second_root = lib_add(&mut app, &second);
    let overflow_found = fixtures::write_photo(&fx.root, "overflow.jpg").unwrap();
    let outside = fixtures::write_photo(&second, "outside.jpg").unwrap();
    let report = app
        .apply_watch_event(&WatchEvent {
            root: root.id.clone(),
            kind: WatchKind::Overflow,
        })
        .unwrap()
        .expect("overflow rescan report");
    assert_eq!(report.roots.len(), 1);
    assert_eq!(report.roots[0].id, root.id);
    assert!(app.store().photo(&overflow_found).unwrap().is_some());
    assert!(app.store().photo(&outside).unwrap().is_none());
    assert_eq!(app.status(&second_root), RootStatus::Available);

    let moved = fx.base.join("found-root");
    fs::rename(&fx.root, &moved).unwrap();
    app.apply_watch_event(&WatchEvent {
        root: root.id.clone(),
        kind: WatchKind::RootLost,
    })
    .unwrap();
    assert!(app.store().photo(&rename_to).unwrap().is_some());
    let after_return = fixtures::write_photo(&moved, "after-return.jpg").unwrap();
    let report = app
        .apply_watch_event(&WatchEvent {
            root: root.id.clone(),
            kind: WatchKind::RootFound {
                path: moved.clone(),
            },
        })
        .unwrap()
        .expect("found-root rescan report");
    assert_eq!(report.roots.len(), 1);
    assert_eq!(app.roots()[0].path, moved);
    assert!(app.store().photo(&after_return).unwrap().is_some());
    fx.cleanup();
}

// UI section (P3-I5): the Folder Manager and Guided Import, driven through the
// controller the window itself calls. State-level, as the rest of this phase:
// what the window would draw, read from the snapshot it draws.

use fotella_app::library_ui::LibraryController;
use fotella_ui::gallery::{LibraryRootStatus, LibrarySnapshot, LibrarySurface};

fn ui_open(fx: &Fx, volumes: Arc<AcceptanceVolumes>) -> LibraryController {
    LibraryController::open_with_source(&fx.db, &fx.journal, volumes).unwrap()
}

/// Poll as the window does until nothing is running.
fn ui_settled(ui: &LibraryController) -> LibrarySnapshot {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        LibrarySurface::start_scan(ui).unwrap();
        let snapshot = ui.snapshot();
        if !snapshot.busy {
            return snapshot;
        }
        assert!(Instant::now() < deadline, "the controller never settled");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn ui_shown(snapshot: &LibrarySnapshot) -> Vec<PathBuf> {
    snapshot.entries.iter().map(|e| e.path.clone()).collect()
}

/// A camera card: `<base>/card/DCIM/100CANON` with `n` photos, mounted.
fn ui_card(fx: &Fx, volumes: &AcceptanceVolumes, n: usize) -> (PathBuf, Vec<PathBuf>) {
    let folder = fx.card.join("100CANON");
    fs::create_dir_all(&folder).unwrap();
    let photos = lib_photos(&folder, "card", n);
    volumes
        .mounted
        .lock()
        .unwrap()
        .push(fx.card.parent().unwrap().to_path_buf());
    (folder, photos)
}

#[test]
fn ui_root_added_through_the_folder_manager_reaches_the_index() {
    let fx = Fx::new("ui-add-root");
    let photos = lib_photos(&fx.dest, "added", 3);
    let ui = ui_open(&fx, Arc::default());
    assert!(ui_settled(&ui).entries.is_empty(), "nothing before the add");
    ui.add_root_path(&fx.root).unwrap();
    let snapshot = ui_settled(&ui);
    assert_eq!(snapshot.roots.len(), 1);
    assert_eq!(snapshot.roots[0].status, LibraryRootStatus::Available);
    assert_eq!(snapshot.roots[0].folders, vec![fx.dest.clone()]);
    let mut shown = ui_shown(&snapshot);
    shown.sort();
    assert_eq!(shown, photos);
    let index = CatalogIndex::open(&fx.db).unwrap();
    assert_eq!(index.count().unwrap(), 3);
    fx.cleanup();
}

#[test]
fn ui_root_added_while_a_scan_runs_is_scanned_too() {
    let fx = Fx::new("ui-add-during");
    let second = fx.base.join("second");
    fs::create_dir_all(&second).unwrap();
    let first = lib_photos(&fx.dest, "first", 2);
    let later = lib_photos(&second, "second", 2);
    let ui = ui_open(&fx, Arc::default());
    ui.add_root_path(&fx.root).unwrap();
    LibrarySurface::start_scan(&ui).unwrap();
    ui.add_root_path(&second).unwrap();
    let snapshot = ui_settled(&ui);
    let shown = ui_shown(&snapshot);
    for photo in first.iter().chain(&later) {
        assert!(shown.contains(photo), "{} is missing", photo.display());
    }
    fx.cleanup();
}

#[test]
fn ui_removed_root_loses_its_rows_and_keeps_its_files() {
    let fx = Fx::new("ui-remove-root");
    let photos = lib_photos(&fx.dest, "kept", 2);
    let ui = ui_open(&fx, Arc::default());
    ui.add_root_path(&fx.root).unwrap();
    let id = ui_settled(&ui).roots[0].id.clone();
    let removed = ui.remove_root_id(&id).unwrap();
    assert_eq!(removed.len(), 2);
    let snapshot = ui_settled(&ui);
    assert!(snapshot.roots.is_empty());
    assert!(snapshot.entries.is_empty());
    assert_eq!(CatalogIndex::open(&fx.db).unwrap().count().unwrap(), 0);
    for photo in &photos {
        assert!(photo.is_file(), "{} was deleted", photo.display());
    }
    assert!(fx.root.join(fotella_catalog::ROOT_MARKER_NAME).is_file());
    fx.cleanup();
}

/// A mutation stops the running pass itself, because the library would answer
/// `ScanActive` otherwise (contract section 17.7), and the scan it stopped is
/// still owed.
#[test]
fn ui_remove_during_a_scan_is_not_refused() {
    let fx = Fx::new("ui-remove-during");
    let second = fx.base.join("second");
    fs::create_dir_all(&second).unwrap();
    lib_photos(&fx.dest, "gone", 40);
    let kept = lib_photos(&second, "stay", 2);
    let ui = ui_open(&fx, Arc::default());
    ui.add_root_path(&fx.root).unwrap();
    ui.add_root_path(&second).unwrap();
    let id = ui.snapshot().roots[0].id.clone();
    LibrarySurface::start_scan(&ui).unwrap();
    ui.remove_root_id(&id).unwrap();
    let snapshot = ui_settled(&ui);
    assert_eq!(snapshot.roots.len(), 1);
    let mut shown = ui_shown(&snapshot);
    shown.sort();
    assert_eq!(shown, kept);
    fx.cleanup();
}

#[test]
fn ui_add_file_indexes_a_photo_in_a_root_and_refuses_the_rest() {
    let fx = Fx::new("ui-add-file");
    let ui = ui_open(&fx, Arc::default());
    ui.add_root_path(&fx.root).unwrap();
    ui_settled(&ui);
    let inside = fixtures::write_photo(&fx.dest, "single.jpg").unwrap();
    ui.add_file_path(&inside).unwrap();
    let snapshot = ui_settled(&ui);
    assert_eq!(ui_shown(&snapshot), vec![inside.clone()]);
    assert_eq!(CatalogIndex::open(&fx.db).unwrap().count().unwrap(), 1);

    // Outside every root: no row, and the caller is told.
    let outside = fixtures::write_photo(&fx.base, "outside.jpg").unwrap();
    let reason = ui.add_file_path(&outside).unwrap_err();
    assert!(
        reason.contains("outside every available library folder"),
        "{reason}"
    );
    // Not a photo: the path used to report success having added nothing.
    let note = fx.dest.join("note.txt");
    fs::write(&note, b"not a photo").unwrap();
    let reason = ui.add_file_path(&note).unwrap_err();
    assert!(reason.contains("not a supported photo"), "{reason}");
    // Inside a nested library: a scan would prune the row.
    let nested = fx.root.join("nested");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join(fotella_catalog::ROOT_MARKER_NAME), b"x").unwrap();
    let inner = fixtures::write_photo(&nested, "inner.jpg").unwrap();
    let reason = ui.add_file_path(&inner).unwrap_err();
    assert!(reason.contains("nested library"), "{reason}");
    assert_eq!(CatalogIndex::open(&fx.db).unwrap().count().unwrap(), 1);
    assert_eq!(ui.snapshot().status, reason);
    fx.cleanup();
}

#[test]
fn ui_mounted_volume_import_reaches_the_journal_and_the_index() {
    let fx = Fx::new("ui-import");
    let volumes = Arc::new(AcceptanceVolumes::default());
    let (folder, photos) = ui_card(&fx, &volumes, 3);
    let ui = ui_open(&fx, volumes);
    ui.add_root_path(&fx.root).unwrap();
    ui_settled(&ui);
    ui.refresh_sources().unwrap();
    let snapshot = ui.snapshot();
    assert_eq!(snapshot.sources.len(), 1);
    assert!(snapshot.sources[0].supported);
    assert_eq!(snapshot.sources[0].folders, vec![folder.clone()]);

    LibrarySurface::import_folder(&ui, &folder, false).unwrap();
    let snapshot = ui_settled(&ui);
    assert_eq!(snapshot.imports.len(), 1);
    let import = &snapshot.imports[0];
    assert_eq!((import.completed, import.total), (3, 3));
    assert_eq!(import.states, vec![("cataloged".to_owned(), 3)]);
    assert!(!import.erase_offered, "erase was not requested");
    assert!(import.erase_refusal.is_none());

    let journal = ImportJournal::open(&fx.journal).unwrap();
    assert_eq!(journal.shoots().len(), 1);
    let index = CatalogIndex::open(&fx.db).unwrap();
    let shown = ui_shown(&snapshot);
    for source in &photos {
        let dest = fx
            .root
            .join("Imported Photos")
            .join(source.file_name().unwrap());
        assert!(dest.is_file());
        assert!(source.is_file(), "an import never moves the card's copy");
        assert!(index.photo(&dest).unwrap().is_some());
        assert!(shown.contains(&dest), "{} is not shown", dest.display());
    }
    fx.cleanup();
}

#[test]
fn ui_direct_device_returns_the_explicit_unsupported_result() {
    let fx = Fx::new("ui-direct");
    let volumes = Arc::new(AcceptanceVolumes::default());
    volumes.direct.lock().unwrap().push(DirectDevice {
        protocol: DirectProtocol::Ptp,
        name: "Camera over USB".into(),
    });
    let ui = ui_open(&fx, volumes);
    // A capability result, not an error.
    ui.refresh_sources().unwrap();
    let snapshot = ui.snapshot();
    assert_eq!(snapshot.sources.len(), 1);
    let source = &snapshot.sources[0];
    assert_eq!(source.label, "Camera over USB");
    assert!(!source.supported);
    assert!(source.folders.is_empty());
    assert_eq!(source.capability, "direct PTP is unsupported in 1.0");
    fx.cleanup();
}

#[test]
fn ui_erase_refusal_is_visible_to_the_caller() {
    let fx = Fx::new("ui-erase");
    let volumes = Arc::new(AcceptanceVolumes::default());
    let (folder, photos) = ui_card(&fx, &volumes, 2);
    let ui = ui_open(&fx, volumes);
    ui.add_root_path(&fx.root).unwrap();
    ui_settled(&ui);

    // Not requested: the whole shoot is refused, and the reason reaches the
    // panel. The engine's own notices do not carry this one.
    let shoot = ui.import_folder_now(&folder, false).unwrap();
    assert!(!ui_settled(&ui).imports[0].erase_offered);
    let report = ui.erase_now(shoot).unwrap();
    assert!(report.blocked.is_some());
    let snapshot = ui_settled(&ui);
    assert!(
        snapshot.imports[0].notices[0].starts_with("Erase refused:"),
        "{:?}",
        snapshot.imports[0].notices
    );
    assert!(
        snapshot.status.starts_with("Erase refused:"),
        "{}",
        snapshot.status
    );
    for photo in &photos {
        assert!(photo.is_file());
    }
    fx.cleanup();

    // Requested, then a source changes on the card: refused entry by entry.
    let fx = Fx::new("ui-erase-changed");
    let volumes = Arc::new(AcceptanceVolumes::default());
    let (folder, photos) = ui_card(&fx, &volumes, 2);
    let ui = ui_open(&fx, volumes);
    ui.add_root_path(&fx.root).unwrap();
    ui_settled(&ui);
    let shoot = ui.import_folder_now(&folder, true).unwrap();
    assert!(
        ui_settled(&ui).imports[0].erase_offered,
        "eligible and requested"
    );
    let mut changed = fs::read(&photos[1]).unwrap();
    changed.extend_from_slice(b"changed on the card");
    fs::write(&photos[1], &changed).unwrap();
    let report = ui.erase_now(shoot).unwrap();
    assert_eq!(report.refused, vec![1]);
    assert_eq!(report.erased, vec![0]);
    let snapshot = ui_settled(&ui);
    let import = &snapshot.imports[0];
    assert!(
        import
            .notices
            .iter()
            .any(|n| n.contains("left on the source")),
        "{:?}",
        import.notices
    );
    assert!(!import.erase_offered, "a failed entry ends eligibility");
    assert!(import.erase_refusal.is_some(), "and the panel says why");
    assert!(photos[1].is_file(), "the changed source stays on the card");
    assert!(!photos[0].exists(), "the matching source was erased");
    fx.cleanup();
}

/// The defect window-first startup closes: the legacy scan failed outright on
/// an unreadable subdirectory. Now the photos around it arrive and the
/// directories the walk skipped are on screen.
#[cfg(unix)]
#[test]
fn ui_skipped_directories_are_reported_on_screen() {
    use std::os::unix::fs::PermissionsExt;
    let fx = Fx::new("ui-skipped");
    let photos = lib_photos(&fx.dest, "readable", 2);
    let locked = fx.root.join("locked");
    fs::create_dir_all(&locked).unwrap();
    lib_photos(&locked, "hidden", 1);
    let nested = fx.root.join("other-library");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join(fotella_catalog::ROOT_MARKER_NAME), b"x").unwrap();
    lib_photos(&nested, "nested", 1);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();

    let ui = ui_open(&fx, Arc::default());
    ui.add_root_path(&fx.root).unwrap();
    let snapshot = ui_settled(&ui);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();

    let root = &snapshot.roots[0];
    assert_eq!(root.unreadable, vec![locked.clone()]);
    assert_eq!(root.nested_roots, vec![nested.clone()]);
    assert!(
        snapshot.status.contains("2 folders skipped"),
        "{}",
        snapshot.status
    );
    let mut shown = ui_shown(&snapshot);
    shown.sort();
    assert_eq!(shown, photos, "the scan went on around them");
    fx.cleanup();
}

/// A refused sidecar used to replace the report, losing what the scan skipped,
/// and an emptied report asked for the scan again on every tick.
#[test]
fn ui_refused_sidecar_keeps_the_report_and_does_not_respawn_the_scan() {
    let fx = Fx::new("ui-refused");
    lib_photos(&fx.dest, "photo", 1);
    fs::write(fx.dest.join(FOTELLA_SIDECAR), [0xff, 0xfe, 0x00, 0xff]).unwrap();
    let ui = ui_open(&fx, Arc::default());
    ui.add_root_path(&fx.root).unwrap();
    let snapshot = ui_settled(&ui);
    assert_eq!(snapshot.refused_sidecars.len(), 1, "{snapshot:?}");
    assert!(
        snapshot.status.contains("1 sidecars refused"),
        "{}",
        snapshot.status
    );
    assert_eq!(snapshot.entries.len(), 1, "the row stands");
    // Settled means settled: more polls start nothing and change nothing.
    for _ in 0..5 {
        LibrarySurface::start_scan(&ui).unwrap();
        std::thread::sleep(Duration::from_millis(5));
        let again = ui.snapshot();
        assert!(!again.busy && !again.scanning);
        assert_eq!(again.revision, snapshot.revision);
    }
    fx.cleanup();
}

#[test]
fn ui_unreadable_library_opens_and_says_so() {
    let fx = Fx::new("ui-corrupt");
    fs::write(
        fx.db.with_file_name(LIBRARY_FILE_NAME),
        b"not a library file",
    )
    .unwrap();
    let ui = ui_open(&fx, Arc::default());
    let snapshot = ui_settled(&ui);
    assert_eq!(snapshot.roots.len(), 1);
    assert_eq!(snapshot.roots[0].status, LibraryRootStatus::Corrupt);
    assert!(
        ui.add_root_path(&fx.root).is_err(),
        "no mutation of a damaged file"
    );
    assert_eq!(
        fs::read(fx.db.with_file_name(LIBRARY_FILE_NAME)).unwrap(),
        b"not a library file"
    );
    fx.cleanup();
}

#[test]
fn ui_absent_and_marker_missing_roots_show_their_status() {
    let fx = Fx::new("ui-status");
    let second = fx.base.join("second");
    fs::create_dir_all(&second).unwrap();
    let ui = ui_open(&fx, Arc::default());
    ui.add_root_path(&fx.root).unwrap();
    ui.add_root_path(&second).unwrap();
    ui_settled(&ui);
    fs::remove_file(fx.root.join(fotella_catalog::ROOT_MARKER_NAME)).unwrap();
    fs::remove_dir_all(&second).unwrap();
    LibrarySurface::reread(&ui);
    let snapshot = ui_settled(&ui);
    assert_eq!(snapshot.roots[0].status, LibraryRootStatus::MarkerMissing);
    assert_eq!(snapshot.roots[1].status, LibraryRootStatus::Absent);
    fx.cleanup();
}

// --- WI-16: duplicates by content, suffix for a same name, kill and resume ---

fn dup_states(imp: &Importer, shoot: ShootId, n: u32) -> Vec<StateDetail> {
    (0..n).map(|e| latest(imp, shoot, e)).collect()
}

fn dest_names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| !n.starts_with('.'))
        .collect();
    v.sort();
    v
}

#[test]
fn reimport_same_card_skips_duplicates_and_erase_still_eligible() {
    let fx = Fx::new("wi16-reimport");
    let sources = fx.sources(&["a.jpg", "b.jpg", "c.jpg"]);
    let mut imp = fx.importer();
    let first = imp.run(&fx.plan(sources.clone())).unwrap();
    assert!(dup_states(&imp, first, 3)
        .iter()
        .all(|d| matches!(d, StateDetail::Cataloged { .. })));
    let before = dest_names(&fx.dest);
    let second = imp.run(&fx.plan(sources.clone())).unwrap();
    for d in dup_states(&imp, second, 3) {
        assert!(matches!(d, StateDetail::Duplicate { .. }), "{d:?}");
    }
    // Nothing new in the library, no staging file, no suffixed copy.
    assert_eq!(dest_names(&fx.dest), before);
    assert!(no_staging_left(&fx.dest));
    // The duplicates leave the shoot erase-eligible, and erase leaves the
    // card copies of duplicates alone.
    assert!(imp.journal().erase_eligible(second).unwrap());
    imp.erase(second).unwrap();
    for s in &sources {
        assert!(s.exists(), "{} was erased", s.display());
    }
    drop(imp);
    fx.cleanup();
}

/// E17: Picasa's "Detect duplicates while importing" switched off. The same
/// card imported again lands under free names, every entry catalogued, none
/// failed with a destination collision, bytes equal to the card; and with the
/// choice back on, the same sources are duplicates again.
#[test]
fn with_duplicate_detection_off_a_reimport_copies_under_free_names() {
    let fx = Fx::new("e17-dup-off");
    let sources = fx.sources(&["a.jpg", "b.jpg"]);
    let mut imp = fx.importer();
    let first = imp.run(&fx.plan(sources.clone())).unwrap();
    assert!(dup_states(&imp, first, 2)
        .iter()
        .all(|d| matches!(d, StateDetail::Cataloged { .. })));

    let mut off = fx.importer().with_detect_duplicates(false);
    let second = off.run(&fx.plan(sources.clone())).unwrap();
    for d in dup_states(&off, second, 2) {
        assert!(matches!(d, StateDetail::Cataloged { .. }), "{d:?}");
    }
    assert_eq!(
        dest_names(&fx.dest),
        ["a-1.jpg", "a.jpg", "b-1.jpg", "b.jpg"]
    );
    for (copy, source) in [("a-1.jpg", &sources[0]), ("b-1.jpg", &sources[1])] {
        assert_eq!(
            fs::read(fx.dest.join(copy)).unwrap(),
            fs::read(source).unwrap(),
            "{copy} holds the card bytes"
        );
    }
    assert!(no_staging_left(&fx.dest));

    let mut on = fx.importer().with_detect_duplicates(true);
    let third = on.run(&fx.plan(sources.clone())).unwrap();
    for d in dup_states(&on, third, 2) {
        assert!(matches!(d, StateDetail::Duplicate { .. }), "{d:?}");
    }
    assert_eq!(dest_names(&fx.dest).len(), 4, "nothing more copied");
    drop((imp, off, on));
    fx.cleanup();
}

#[test]
fn reimport_detects_duplicate_of_unhashed_library_file() {
    let fx = Fx::new("wi16-unhashed");
    let sources = fx.sources(&["a.jpg"]);
    // The same bytes sit in the library under another name, indexed by a
    // scan that has not hashed them yet.
    let other = fx.root.join("elsewhere");
    fs::create_dir_all(&other).unwrap();
    let held = other.join("holiday.jpg");
    fs::copy(&sources[0], &held).unwrap();
    let mut imp = fx.importer();
    {
        let mut idx = CatalogIndex::open(&fx.db).unwrap();
        let meta = fs::metadata(&held).unwrap();
        idx.upsert_all(&[fotella_catalog::ScannedPhoto {
            path: held.clone(),
            size: meta.len(),
            modified: meta.modified().ok(),
            extension: "jpg".into(),
        }])
        .unwrap();
        assert_eq!(idx.pending_hashes(10).unwrap().len(), 1);
    }
    let shoot = imp.run(&fx.plan(sources.clone())).unwrap();
    assert!(matches!(
        latest(&imp, shoot, 0),
        StateDetail::Duplicate { .. }
    ));
    assert!(dest_names(&fx.dest).is_empty());
    // The hash was kept for the next import.
    let idx = CatalogIndex::open(&fx.db).unwrap();
    assert!(idx.pending_hashes(10).unwrap().is_empty());
    drop(imp);
    fx.cleanup();
}

#[test]
fn same_name_different_bytes_gets_suffix() {
    let fx = Fx::new("wi16-suffix");
    let sources = fx.sources(&["a.jpg", "b.jpg"]);
    let held = b"a different photo with the same name".to_vec();
    fs::write(fx.dest.join("b.jpg"), &held).unwrap();
    let mut imp = fx.importer();
    let shoot = imp.run(&fx.plan(sources.clone())).unwrap();
    for d in dup_states(&imp, shoot, 2) {
        assert!(matches!(d, StateDetail::Cataloged { .. }), "{d:?}");
    }
    assert_eq!(fs::read(fx.dest.join("b.jpg")).unwrap(), held);
    assert_eq!(
        fs::read(fx.dest.join("b-1.jpg")).unwrap(),
        fs::read(&sources[1]).unwrap()
    );
    assert_eq!(dest_names(&fx.dest), ["a.jpg", "b-1.jpg", "b.jpg"]);
    // Two sources of one name in one plan take two names, too.
    let other_card = fx.base.join("card2");
    fs::create_dir_all(&other_card).unwrap();
    let twin = other_card.join("a.jpg");
    fs::write(&twin, b"twin bytes that differ from a.jpg").unwrap();
    let again = imp
        .run(&fx.plan(vec![twin.clone(), fx.card.join("a.jpg")]))
        .unwrap();
    assert!(matches!(
        latest(&imp, again, 0),
        StateDetail::Cataloged { .. }
    ));
    assert!(matches!(
        latest(&imp, again, 1),
        StateDetail::Duplicate { .. }
    ));
    assert!(fx.dest.join("a-1.jpg").exists());
    drop(imp);
    fx.cleanup();
}

#[test]
fn kill_during_import_resumes_without_duplicates() {
    let fx = Fx::new("wi16-kill");
    let sources = fx.sources(&["a.jpg", "b.jpg", "c.jpg"]);
    // a.jpg is already in the library from an earlier import.
    let earlier = {
        let mut first = fx.importer();
        first.run(&fx.plan(vec![sources[0].clone()])).unwrap()
    };
    let hook = FaultHook::new().arm(Checkpoint::StagedAppend { entry: 1 }, Fault::Crash);
    let mut imp = fx.importer().with_fault_hook(hook);
    // Erase is off so recovery leaves the states for the assertions.
    let mut plan = fx.plan(sources.clone());
    plan.erase_requested = false;
    let crashed = imp.run(&plan);
    assert!(
        matches!(crashed, Err(ImportError::Crashed(_))),
        "{crashed:?}"
    );
    drop(imp);
    let mut resumed = fx.importer();
    resumed.recover().unwrap();
    // Shoot ids are random, so the crashed shoot is the one that is not the
    // earlier import.
    let shoot = fs::read_dir(&fx.journal)
        .unwrap()
        .filter_map(|e| {
            let path = e.unwrap().path();
            let stem = path.file_stem()?.to_string_lossy().into_owned();
            ShootId::parse_hex(&stem)
        })
        .find(|id| *id != earlier)
        .expect("the crashed shoot has a journal file");
    let states = dup_states(&resumed, shoot, 3);
    assert!(
        matches!(states[0], StateDetail::Duplicate { .. }),
        "{states:?}"
    );
    assert!(
        matches!(states[1], StateDetail::Cataloged { .. }),
        "{states:?}"
    );
    assert!(
        matches!(states[2], StateDetail::Cataloged { .. }),
        "{states:?}"
    );
    // One copy of each photo, no suffixed twin, no staging file.
    assert_eq!(dest_names(&fx.dest), ["a.jpg", "b.jpg", "c.jpg"]);
    assert!(no_staging_left(&fx.dest));
    // A second recovery changes nothing.
    let names = dest_names(&fx.dest);
    resumed.recover().unwrap();
    assert_eq!(dest_names(&fx.dest), names);
    drop(resumed);
    fx.cleanup();
}
