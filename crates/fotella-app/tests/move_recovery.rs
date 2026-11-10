//! WI-09: the move-intent journal and startup recovery of interrupted moves.
//!
//! Each case builds a real library (photos, sidecars, an index), runs a move
//! through `SidecarMetadata` with the journal installed and a fault seam that
//! stops it after one step, drops the store as a crash would, and then runs
//! the startup function `recover_pending_moves` on the surviving tree.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use fotella_app::metadata::{IntentHook, MoveHook, MoveStep, SidecarMetadata};
use fotella_app::moves::{
    journal_path, read_journal, recover_pending_moves, MoveJournal, MoveOutcome, Record,
};
use fotella_app::sidecar::{read_optional, FOTELLA_SIDECAR};
use fotella_catalog::{CatalogIndex, DurableMetadata, HiddenFilter, LosslessIni, Query, Scanner};
use fotella_ui::metadata::MetadataStore;

const HEADER: &[u8] = b"FTMV\x01";

/// The test entry points. They sit in a module named after the file so that
/// `cargo test -p fotella-app move_recovery` selects them (the filter matches
/// test paths, not binary names); each runs the body of the same name below.
mod move_recovery {
    #[test]
    fn move_killed_after_each_step_recovers_on_startup() {
        super::move_killed_after_each_step_recovers_on_startup();
    }
    #[test]
    fn recover_refuses_when_destination_differs_and_overwrites_nothing() {
        super::recover_refuses_when_destination_differs_and_overwrites_nothing();
    }
    #[test]
    fn startup_recovery_is_idempotent() {
        super::startup_recovery_is_idempotent();
    }
    #[test]
    fn journal_compacts_when_all_done() {
        super::journal_compacts_when_all_done();
    }
    #[test]
    fn intent_for_offline_root_survives_startup_and_compaction() {
        super::intent_for_offline_root_survives_startup_and_compaction();
    }
    #[test]
    fn torn_tail_is_preserved_then_truncated() {
        super::torn_tail_is_preserved_then_truncated();
    }
    #[test]
    fn corrupt_frame_renames_journal_and_does_not_recover() {
        super::corrupt_frame_renames_journal_and_does_not_recover();
    }
    #[test]
    fn same_folder_rename_moves_records_within_and_recovers() {
        super::same_folder_rename_moves_records_within_and_recovers();
    }
    #[test]
    fn rebuilt_index_still_finishes_a_pending_move() {
        super::rebuilt_index_still_finishes_a_pending_move();
    }
}

/// A library whose move of b.jpg stopped after the image step, with its
/// index then replaced by a fresh empty one, as a rebuild leaves it.
fn half_moved_with_fresh_index(name: &str) -> Lib {
    let lib = Lib::new(name);
    let store = lib.store().with_move_fault(stop_at(MoveStep::File));
    store.move_photo(&lib.b, &lib.moved).unwrap_err();
    drop(store);
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", lib.db.display()));
    }
    drop(CatalogIndex::open(&lib.db).unwrap());
    lib
}

fn rebuilt_index_still_finishes_a_pending_move() {
    // Not rebuilt, empty index: the existing refusal, nothing changed.
    let lib = half_moved_with_fresh_index("rebuilt-false");
    let new_b = lib.moved.join("b.jpg");
    let before = (
        std::fs::read(&new_b).unwrap(),
        std::fs::read(lib.dir.join(FOTELLA_SIDECAR)).unwrap(),
        std::fs::read(lib.moved.join(FOTELLA_SIDECAR)).ok(),
    );
    let report = recover_pending_moves(&lib.db, &lib.journal, false);
    assert!(
        matches!(report.outcomes[0].1, MoveOutcome::Refused { .. }),
        "{:?}",
        report.outcomes
    );
    let after = (
        std::fs::read(&new_b).unwrap(),
        std::fs::read(lib.dir.join(FOTELLA_SIDECAR)).unwrap(),
        std::fs::read(lib.moved.join(FOTELLA_SIDECAR)).ok(),
    );
    assert_eq!(after, before);
    assert!(!lib.b.exists());
    lib.cleanup();

    // Rebuilt: the file and sidecar steps finish, the row is left to the scan.
    let lib = half_moved_with_fresh_index("rebuilt-true");
    let new_b = lib.moved.join("b.jpg");
    let report = recover_pending_moves(&lib.db, &lib.journal, true);
    assert_eq!(report.outcomes.len(), 1);
    assert_eq!(report.outcomes[0].1, MoveOutcome::Completed);
    assert!(report.notices.is_empty(), "{:?}", report.notices);
    assert!(new_b.is_file() && !lib.b.exists());
    assert!(has_records(&lib.moved, "b.jpg"));
    assert!(!has_records(&lib.dir, "b.jpg"));
    assert!(has_records(&lib.dir, "a.jpg"));
    assert!(lib.row_at(&new_b).is_none() && lib.row_at(&lib.b).is_none());
    assert_eq!(std::fs::read(&lib.journal).unwrap(), HEADER);
    lib.cleanup();
}

fn tempdir(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let d = std::env::temp_dir().join(format!("fotella-wi09-{}-{name}-{nanos}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

struct Lib {
    root: PathBuf,
    dir: PathBuf,
    moved: PathBuf,
    db: PathBuf,
    journal: PathBuf,
    a: PathBuf,
    b: PathBuf,
}

impl Lib {
    fn new(name: &str) -> Lib {
        let root = tempdir(name);
        let dir = root.join("photos");
        let moved = dir.join("moved");
        std::fs::create_dir_all(&moved).unwrap();
        let a = dir.join("a.jpg");
        let b = dir.join("b.jpg");
        std::fs::write(&a, b"photo a bytes").unwrap();
        std::fs::write(&b, b"photo b bytes").unwrap();
        let db = root.join("library.sqlite");
        let journal = journal_path(&db);
        let lib = Lib {
            root,
            dir,
            moved,
            db,
            journal,
            a,
            b,
        };
        let store = lib.store();
        store.project_all(&[lib.a.clone(), lib.b.clone()]).unwrap();
        for p in [&lib.a, &lib.b] {
            store
                .write(
                    p,
                    &DurableMetadata {
                        caption: Some(format!("caption of {}", p.display())),
                        star: Some(true),
                        ..DurableMetadata::default()
                    },
                )
                .unwrap();
        }
        lib
    }

    /// A store over the index, with the journal installed. Scans the tree.
    fn store(&self) -> SidecarMetadata {
        let mut index = CatalogIndex::open(&self.db).unwrap();
        for d in [&self.dir, &self.moved] {
            let scanned = Scanner::with_defaults().scan(d).unwrap();
            index.upsert_all(&scanned).unwrap();
        }
        SidecarMetadata::new(index, None).with_move_journal(self.journal.clone())
    }

    /// A store over the index with no scan, so the tree is what a crash left.
    fn bare_store(&self) -> SidecarMetadata {
        SidecarMetadata::new(CatalogIndex::open(&self.db).unwrap(), None)
            .with_move_journal(self.journal.clone())
    }

    fn rows_named(&self, name: &str) -> Vec<String> {
        let index = CatalogIndex::open(&self.db).unwrap();
        index
            .query(&Query {
                hidden: HiddenFilter::Include,
                ..Query::default()
            })
            .unwrap()
            .into_iter()
            .map(|r| r.path)
            .filter(|p| Path::new(p).file_name().and_then(|n| n.to_str()) == Some(name))
            .collect()
    }

    fn row_at(&self, p: &Path) -> Option<i64> {
        CatalogIndex::open(&self.db).unwrap().id_for(p).unwrap()
    }

    fn cleanup(self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn sidecar(dir: &Path) -> LosslessIni {
    let bytes = read_optional(&dir.join(FOTELLA_SIDECAR)).unwrap();
    LosslessIni::parse_bytes(bytes.as_deref()).unwrap()
}

fn has_records(dir: &Path, name: &str) -> bool {
    sidecar(dir).section(&format!("fotella.meta:{name}")).is_some()
}

fn stop_at(stop: MoveStep) -> Arc<MoveHook> {
    Arc::new(move |s: MoveStep| {
        if s == stop {
            Err("injected crash".into())
        } else {
            Ok(())
        }
    })
}

fn stop_at_intent() -> Arc<IntentHook> {
    Arc::new(|| Err("injected crash".into()))
}

/// Files in `dir` whose names start with `prefix`.
fn named(dir: &Path, prefix: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(prefix))
        })
        .collect();
    out.sort();
    out
}

fn move_killed_after_each_step_recovers_on_startup() {
    // None is the intent step: the journal append, before the image moves.
    let stops = [
        None,
        Some(MoveStep::File),
        Some(MoveStep::DestSidecar),
        Some(MoveStep::SrcSidecar),
        Some(MoveStep::IndexRow),
    ];
    for stop in stops {
        let lib = Lib::new(&format!("each-step-{stop:?}"));
        let store = lib.store();
        let store = match stop {
            None => store.with_intent_fault(stop_at_intent()),
            Some(step) => store.with_move_fault(stop_at(step)),
        };
        let err = store.move_photo(&lib.b, &lib.moved).unwrap_err();
        assert!(err.contains("injected crash"), "{stop:?}: {err}");
        drop(store);
        // The intent is in the journal, with no done.
        let records = read_journal(&lib.journal).unwrap().records;
        assert_eq!(records.len(), 1, "{stop:?}: {records:?}");
        assert!(matches!(records[0], Record::Intent(_)));

        let report = recover_pending_moves(&lib.db, &lib.journal, false);
        assert_eq!(report.outcomes.len(), 1, "{stop:?}");
        assert!(report.notices.is_empty(), "{stop:?}: {:?}", report.notices);
        let new_b = lib.moved.join("b.jpg");
        let (here, gone, here_dir, gone_dir) = match stop {
            None => {
                assert_eq!(report.outcomes[0].1, MoveOutcome::NotStarted);
                (&lib.b, &new_b, &lib.dir, &lib.moved)
            }
            Some(_) => {
                assert_eq!(report.outcomes[0].1, MoveOutcome::Completed, "{stop:?}");
                (&new_b, &lib.b, &lib.moved, &lib.dir)
            }
        };
        assert!(here.is_file() && !gone.exists(), "{stop:?}: one image");
        assert_eq!(std::fs::read(here).unwrap(), b"photo b bytes");
        assert!(has_records(here_dir, "b.jpg"), "{stop:?}: records here");
        assert!(!has_records(gone_dir, "b.jpg"), "{stop:?}: no records there");
        assert_eq!(lib.rows_named("b.jpg").len(), 1, "{stop:?}: one row");
        assert!(lib.row_at(here).is_some() && lib.row_at(gone).is_none());
        // The photo's values survived the move.
        let store = lib.bare_store();
        let meta = store.read(here).unwrap();
        assert_eq!(meta.star, Some(true), "{stop:?}");
        drop(store);
        // a.jpg is untouched.
        assert!(has_records(&lib.dir, "a.jpg"));
        // The journal is compacted to an empty valid journal.
        assert_eq!(std::fs::read(&lib.journal).unwrap(), HEADER, "{stop:?}");
        lib.cleanup();
    }
}

fn recover_refuses_when_destination_differs_and_overwrites_nothing() {
    let lib = Lib::new("refuses");
    let store = lib.store().with_intent_fault(stop_at_intent());
    store.move_photo(&lib.b, &lib.moved).unwrap_err();
    drop(store);
    // Someone else's file now sits at the destination.
    let dest = lib.moved.join("b.jpg");
    std::fs::write(&dest, b"a different photo entirely").unwrap();
    let src_before = std::fs::read(&lib.b).unwrap();
    let dst_before = std::fs::read(&dest).unwrap();
    let sidecar_before = std::fs::read(lib.dir.join(FOTELLA_SIDECAR)).unwrap();

    let report = recover_pending_moves(&lib.db, &lib.journal, false);
    assert_eq!(report.outcomes.len(), 1);
    assert!(
        matches!(report.outcomes[0].1, MoveOutcome::Refused { .. }),
        "{:?}",
        report.outcomes
    );
    assert_eq!(std::fs::read(&lib.b).unwrap(), src_before);
    assert_eq!(std::fs::read(&dest).unwrap(), dst_before);
    assert_eq!(
        std::fs::read(lib.dir.join(FOTELLA_SIDECAR)).unwrap(),
        sidecar_before
    );
    assert!(lib.row_at(&lib.b).is_some());
    assert_eq!(report.notices.len(), 1, "{:?}", report.notices);
    let notice = &report.notices[0];
    assert!(notice.contains(&lib.b.display().to_string()), "{notice}");
    assert!(notice.contains(&dest.display().to_string()), "{notice}");

    // Shown once: the next startup neither retries nor repeats it, and the
    // refused intent is kept, never resolved.
    let again = recover_pending_moves(&lib.db, &lib.journal, false);
    assert!(again.outcomes.is_empty() && again.notices.is_empty());
    assert_eq!(std::fs::read(&lib.b).unwrap(), src_before);
    assert_eq!(std::fs::read(&dest).unwrap(), dst_before);
    let records = read_journal(&lib.journal).unwrap().records;
    assert!(matches!(records.as_slice(), [Record::Intent(_), Record::Refused(_)]));
    lib.cleanup();
}

fn startup_recovery_is_idempotent() {
    let lib = Lib::new("idempotent");
    let store = lib.store().with_move_fault(stop_at(MoveStep::DestSidecar));
    store.move_photo(&lib.b, &lib.moved).unwrap_err();
    drop(store);
    let first = recover_pending_moves(&lib.db, &lib.journal, false);
    assert_eq!(first.outcomes[0].1, MoveOutcome::Completed);

    let new_b = lib.moved.join("b.jpg");
    let snap = || {
        let row = CatalogIndex::open(&lib.db).unwrap().photo(&new_b).unwrap();
        (
            std::fs::read(lib.dir.join(FOTELLA_SIDECAR)).unwrap(),
            std::fs::read(lib.moved.join(FOTELLA_SIDECAR)).unwrap(),
            format!("{row:?}"),
            std::fs::read(&lib.journal).unwrap(),
            std::fs::metadata(&lib.journal).unwrap().modified().unwrap(),
        )
    };
    let before = snap();
    let second = recover_pending_moves(&lib.db, &lib.journal, false);
    assert!(second.outcomes.is_empty() && second.notices.is_empty());
    assert_eq!(snap(), before, "the second run wrote something");
    lib.cleanup();
}

fn journal_compacts_when_all_done() {
    let lib = Lib::new("compacts");
    let store = lib.store();
    store.move_photo(&lib.a, &lib.moved).unwrap();
    store.move_photo(&lib.b, &lib.moved).unwrap();
    drop(store);
    let records = read_journal(&lib.journal).unwrap().records;
    assert_eq!(records.len(), 4, "{records:?}");
    assert!(std::fs::read(&lib.journal).unwrap().len() > HEADER.len());

    let report = recover_pending_moves(&lib.db, &lib.journal, false);
    assert!(report.outcomes.is_empty() && report.notices.is_empty());
    assert_eq!(std::fs::read(&lib.journal).unwrap(), HEADER);
    assert!(named(&lib.root, "moves.journal.tmp").is_empty());
    lib.cleanup();
}

fn intent_for_offline_root_survives_startup_and_compaction() {
    let lib = Lib::new("offline");
    let offline = lib.root.join("unmounted-volume");
    let journal = MoveJournal::new(lib.journal.clone());
    let hash = "0".repeat(64);
    let done = journal
        .append_intent(&lib.a, &lib.moved.join("a.jpg"), 1, &hash)
        .unwrap();
    journal.append_done(done).unwrap();
    let pending = journal
        .append_intent(
            &offline.join("src").join("x.jpg"),
            &offline.join("dst").join("x.jpg"),
            7,
            &hash,
        )
        .unwrap();
    drop(journal);

    for run in 0..2 {
        let report = recover_pending_moves(&lib.db, &lib.journal, false);
        assert_eq!(report.outcomes.len(), 1, "run {run}");
        assert_eq!(report.outcomes[0].1, MoveOutcome::Pending, "run {run}");
        assert!(report.notices.is_empty(), "run {run}");
        let records = read_journal(&lib.journal).unwrap().records;
        match records.as_slice() {
            [Record::Intent(i)] => assert_eq!(i.id, pending),
            other => panic!("run {run}: {other:?}"),
        }
    }
    assert!(!offline.exists(), "recovery created the offline folders");
    lib.cleanup();
}

fn torn_tail_is_preserved_then_truncated() {
    let lib = Lib::new("torn");
    let offline = lib.root.join("unmounted-volume");
    let journal = MoveJournal::new(lib.journal.clone());
    journal
        .append_intent(
            &offline.join("s").join("x.jpg"),
            &offline.join("d").join("x.jpg"),
            7,
            &"0".repeat(64),
        )
        .unwrap();
    drop(journal);
    let whole = std::fs::read(&lib.journal).unwrap();
    // A frame declaring 32 payload bytes, cut off after 3 of them.
    let tail: Vec<u8> = [32u8, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 9, 9].to_vec();
    let mut torn = whole.clone();
    torn.extend_from_slice(&tail);
    std::fs::write(&lib.journal, &torn).unwrap();

    let read = read_journal(&lib.journal).unwrap();
    assert_eq!(read.records.len(), 1);
    let kept = read.torn_kept.expect("the torn tail is kept");
    assert!(kept
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .starts_with("moves.journal.torn-"));
    assert_eq!(std::fs::read(&kept).unwrap(), tail);
    assert_eq!(std::fs::read(&lib.journal).unwrap(), whole);

    // Startup over a torn journal keeps the tail and carries on.
    std::fs::write(&lib.journal, &torn).unwrap();
    let report = recover_pending_moves(&lib.db, &lib.journal, false);
    assert_eq!(report.outcomes.len(), 1);
    assert_eq!(report.outcomes[0].1, MoveOutcome::Pending);
    assert_eq!(named(&lib.root, "moves.journal.torn-").len(), 2);
    assert_eq!(std::fs::read(&lib.journal).unwrap(), whole);
    lib.cleanup();
}

fn corrupt_frame_renames_journal_and_does_not_recover() {
    let lib = Lib::new("corrupt");
    let store = lib.store().with_move_fault(stop_at(MoveStep::File));
    store.move_photo(&lib.b, &lib.moved).unwrap_err();
    drop(store);
    let mut bytes = std::fs::read(&lib.journal).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0xff;
    std::fs::write(&lib.journal, &bytes).unwrap();
    let id_before = lib.row_at(&lib.b);
    assert!(id_before.is_some());

    let report = recover_pending_moves(&lib.db, &lib.journal, false);
    assert!(report.outcomes.is_empty(), "{:?}", report.outcomes);
    assert_eq!(report.notices.len(), 1, "{:?}", report.notices);
    let aside = named(&lib.root, "moves.journal.corrupt-");
    assert_eq!(aside.len(), 1);
    assert_eq!(std::fs::read(&aside[0]).unwrap(), bytes);
    assert!(report.notices[0].contains(&aside[0].display().to_string()));
    // A fresh journal; the half-done move was left exactly as it was.
    assert_eq!(std::fs::read(&lib.journal).unwrap(), HEADER);
    assert!(lib.moved.join("b.jpg").is_file() && !lib.b.exists());
    assert!(has_records(&lib.dir, "b.jpg"));
    assert!(!has_records(&lib.moved, "b.jpg"));
    assert_eq!(lib.row_at(&lib.b), id_before);

    // A newer version is left untouched with a notice.
    std::fs::write(&lib.journal, b"FTMV\x09").unwrap();
    let newer = recover_pending_moves(&lib.db, &lib.journal, false);
    assert!(newer.outcomes.is_empty());
    assert_eq!(newer.notices.len(), 1);
    assert_eq!(std::fs::read(&lib.journal).unwrap(), b"FTMV\x09");
    assert_eq!(named(&lib.root, "moves.journal.corrupt-").len(), 1);
    lib.cleanup();
}

fn same_folder_rename_moves_records_within_and_recovers() {
    // A plain rename within the folder.
    let lib = Lib::new("rename-ok");
    let store = lib.store();
    let c = lib.dir.join("c.jpg");
    assert_eq!(store.move_photo_to(&lib.b, &c).unwrap(), c);
    // The same folder and the same name is still refused.
    let err = store.move_photo_to(&lib.a, &lib.a).unwrap_err();
    assert!(err.contains("already in"), "{err}");
    drop(store);
    assert!(c.is_file() && !lib.b.exists());
    assert!(has_records(&lib.dir, "c.jpg") && !has_records(&lib.dir, "b.jpg"));
    assert!(lib.row_at(&c).is_some() && lib.row_at(&lib.b).is_none());
    lib.cleanup();

    // Interrupted renames, finished at startup.
    for stop in [MoveStep::File, MoveStep::DestSidecar, MoveStep::IndexRow] {
        let lib = Lib::new(&format!("rename-{stop:?}"));
        let c = lib.dir.join("c.jpg");
        let store = lib.store().with_move_fault(stop_at(stop));
        let id = lib.row_at(&lib.b);
        store.move_photo_to(&lib.b, &c).unwrap_err();
        drop(store);
        let report = recover_pending_moves(&lib.db, &lib.journal, false);
        assert_eq!(report.outcomes[0].1, MoveOutcome::Completed, "{stop:?}");
        assert!(c.is_file() && !lib.b.exists(), "{stop:?}");
        assert!(has_records(&lib.dir, "c.jpg"), "{stop:?}");
        assert!(!has_records(&lib.dir, "b.jpg"), "{stop:?}");
        assert_eq!(lib.row_at(&c), id, "{stop:?}: the row keeps its id");
        assert!(lib.row_at(&lib.b).is_none());
        assert!(has_records(&lib.dir, "a.jpg"));
        assert_eq!(std::fs::read(&lib.journal).unwrap(), HEADER);
        lib.cleanup();
    }
}
