//! Phase 3 acceptance test: import, crash and resume (contract
//! `docs/2026-11-03-phase-3-import-journal-and-importstate-contract.md`,
//! sections 2, 3, 12 and 14).
//!
//! This increment (P3-I1) carries the roundtrip section: commit order, the
//! finished shoot and its erase, two-pass recovery convergence, the R2
//! falsification through the real uncached read, the verify seam and one
//! destination collision. Crash injection and the fault matrix arrive in
//! P3-I2.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use fotella_app::fixtures;
use fotella_app::import::{ImportPlan, Importer, Step};
use fotella_app::metadata::SidecarMetadata;
use fotella_app::sidecar::FOTELLA_SIDECAR;
use fotella_catalog::import::{
    read_journal, shoot_erase_eligible, FailReason, ImportState, Record, ShootId, ShootView,
    StateDetail,
};
use fotella_catalog::{hash_bytes, CatalogIndex, ImportJournal, RootId};
use fotella_core::durable::{UncachedRead, VerifyRead};

static COUNTER: AtomicU64 = AtomicU64::new(0);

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
        let journal = ImportJournal::open(&self.journal).unwrap();
        let metadata = SidecarMetadata::new(CatalogIndex::open(&self.db).unwrap(), None);
        Importer::new(journal, metadata, CatalogIndex::open(&self.db).unwrap())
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

fn entry_chain(entry: u32) -> Vec<Step> {
    vec![
        Step::StagingFlushed { entry },
        Step::Renamed { entry },
        Step::ParentSynced { entry },
        Step::PublishedDurable { entry },
        Step::VerifyRead { entry },
        Step::VerifiedDurable { entry },
        Step::SidecarPublished { entry },
        Step::IndexCommitted { entry },
        Step::MembershipCommitted { entry },
        Step::CatalogedDurable { entry },
    ]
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
    let steps: Arc<Mutex<Vec<Step>>> = Arc::default();
    let checks = Arc::new(AtomicUsize::new(0));
    let (log, ck) = (steps.clone(), checks.clone());
    let (journal, dest, db) = (fx.journal.clone(), fx.dest.clone(), fx.db.clone());
    let source_bytes: Vec<Vec<u8>> = sources.iter().map(|s| std::fs::read(s).unwrap()).collect();
    let dests: Vec<PathBuf> = ["a.jpg", "b.jpg", "c.jpg"]
        .iter()
        .map(|x| fx.dest.join(x))
        .collect();
    let observer = move |step: Step| {
        match &step {
            Step::IntentDurable { entry } if *entry == n - 1 => {
                // Every intent durable on disk before the first byte.
                let intents = disk_records(&journal)
                    .iter()
                    .filter(|r| matches!(r, Record::Intent { .. }))
                    .count();
                assert_eq!(intents, n as usize);
                assert_eq!(std::fs::read_dir(&dest).unwrap().count(), 0);
                ck.fetch_add(1, Ordering::SeqCst);
            }
            Step::MembershipCommitted { entry } => {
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
            Step::CatalogedDurable { entry } => {
                let view = ShootView::from_records(&disk_records(&journal)).unwrap();
                assert_eq!(shoot_erase_eligible(&view), *entry == n - 1);
                ck.fetch_add(1, Ordering::SeqCst);
            }
            _ => {}
        }
        log.lock().unwrap().push(step);
    };
    let mut imp = fx.importer().with_observer(Box::new(observer));
    imp.run(&fx.plan(sources)).unwrap();

    let mut want: Vec<Step> = (0..n).map(|entry| Step::IntentDurable { entry }).collect();
    want.push(Step::Sealed);
    for entry in 0..n {
        want.extend(entry_chain(entry));
    }
    assert_eq!(*steps.lock().unwrap(), want);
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
    let steps: Arc<Mutex<Vec<Step>>> = Arc::default();
    let log = steps.clone();
    let observer = move |step: Step| {
        if step == (Step::PublishedDurable { entry: 0 }) {
            use std::io::{Seek, SeekFrom, Write};
            // In place: no truncate, same inode.
            let mut f = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&target)
                .unwrap();
            let mut b = [0u8; 1];
            use std::io::Read;
            f.seek(SeekFrom::Start(100)).unwrap();
            f.read_exact(&mut b).unwrap();
            f.seek(SeekFrom::Start(100)).unwrap();
            f.write_all(&[b[0] ^ 0xff]).unwrap();
            fotella_core::durable::flush_file(&f).unwrap();
        }
        log.lock().unwrap().push(step);
    };
    let mut imp = fx.importer().with_observer(Box::new(observer));
    let shoot = imp.run(&fx.plan(sources.clone())).unwrap();

    assert_eq!(
        latest(&imp, shoot, 0),
        StateDetail::Failed {
            reason: FailReason::VerifyMismatch,
            text: None
        }
    );
    let steps = steps.lock().unwrap().clone();
    let at = steps
        .iter()
        .position(|s| *s == Step::VerifyRead { entry: 0 })
        .unwrap();
    assert_eq!(
        steps[at..at + 3],
        [
            Step::VerifyRead { entry: 0 },
            Step::DestinationRemoved { entry: 0 },
            Step::FailedDurable {
                entry: 0,
                reason: FailReason::VerifyMismatch
            },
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
    let mut imp = fx.importer();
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
