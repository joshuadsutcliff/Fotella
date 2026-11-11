//! Tests for the import journal store (contract sections 4 and 5).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use fotella_catalog::journal::new_shoot_id;
use fotella_catalog::{
    FailReason, ImportJournal, ImportState, JournalError, MtimeGranularity, RootId, ShootId,
    SourceIdentity, StateDetail, StoreError,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "fotella-journal-store-{}-{name}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        Scratch(dir)
    }
    fn journal(&self) -> PathBuf {
        self.0.join("journal")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn root() -> RootId {
    RootId::parse("fr-0123456789abcdef").unwrap()
}

fn source(i: u32) -> SourceIdentity {
    SourceIdentity {
        path: PathBuf::from(format!("/Volumes/CARD/DCIM/100CANON/IMG_{i:04}.JPG")),
        len: 1000 + i as u64,
        mtime_secs: 1_762_000_000,
        mtime_nanos: 0,
        granularity: MtimeGranularity::TwoSecond,
        device: 7,
    }
}

fn dest(i: u32) -> PathBuf {
    PathBuf::from(format!("/library/2026/IMG_{i:04}.JPG"))
}

fn file_of(j: &ImportJournal, shoot: ShootId) -> PathBuf {
    j.dir().join(format!("{}.fjournal", shoot.to_hex()))
}

fn len(p: &Path) -> u64 {
    fs::metadata(p).unwrap().len()
}

/// Begin a shoot with `n` intents, sealed.
fn sealed_shoot(j: &mut ImportJournal, n: u32) -> ShootId {
    let s = j.begin_shoot(root(), true).unwrap();
    for i in 0..n {
        j.add_intent(s, i, source(i), dest(i)).unwrap();
    }
    j.seal(s, n).unwrap();
    s
}

fn walk_to_cataloged(j: &mut ImportJournal, s: ShootId, e: u32) {
    j.advance(
        s,
        e,
        StateDetail::Staged {
            len: 1000,
            blake3: [e as u8; 32],
        },
    )
    .unwrap();
    j.advance(
        s,
        e,
        StateDetail::Published {
            file_key: [e as u8; 16],
        },
    )
    .unwrap();
    j.advance(s, e, StateDetail::Verified).unwrap();
    j.advance(
        s,
        e,
        StateDetail::Cataloged {
            photo_id: e as i64 + 1,
        },
    )
    .unwrap();
}

#[test]
fn round_trip_through_reopen() {
    let sc = Scratch::new("roundtrip");
    let mut j = ImportJournal::open(&sc.journal()).unwrap();
    assert!(j.shoots().is_empty());
    let s = sealed_shoot(&mut j, 2);
    walk_to_cataloged(&mut j, s, 0);
    j.fail(s, 1, FailReason::Io, Some("boom".into())).unwrap();
    let before = j.records(s).unwrap().to_vec();
    let r = ImportJournal::open(&sc.journal()).unwrap();
    assert_eq!(r.shoots(), vec![s]);
    assert_eq!(r.records(s).unwrap(), before.as_slice());
    assert!(r.torn_tails().is_empty());
    assert_eq!(
        r.latest_detail(s, 1).unwrap(),
        Some(StateDetail::Failed {
            reason: FailReason::Io,
            text: Some("boom".into())
        })
    );
    assert_eq!(r.intent(s, 0).unwrap(), Some((source(0), dest(0))));
}

#[test]
fn identical_repeat_is_noop() {
    let sc = Scratch::new("repeat");
    let mut j = ImportJournal::open(&sc.journal()).unwrap();
    let s = j.begin_shoot(root(), false).unwrap();
    j.add_intent(s, 0, source(0), dest(0)).unwrap();
    let f = file_of(&j, s);
    let l = len(&f);
    j.add_intent(s, 0, source(0), dest(0)).unwrap();
    assert_eq!(len(&f), l);
    assert_eq!(j.latest_detail(s, 0).unwrap(), Some(StateDetail::Intent));
    j.advance(s, 0, StateDetail::Intent).unwrap();
    assert_eq!(len(&f), l);
    j.seal(s, 1).unwrap();
    let l = len(&f);
    j.seal(s, 1).unwrap();
    let st = StateDetail::Staged {
        len: 1,
        blake3: [1; 32],
    };
    j.advance(s, 0, st.clone()).unwrap();
    let l2 = len(&f);
    assert!(l2 > l);
    j.advance(s, 0, st).unwrap();
    assert_eq!(len(&f), l2);
}

#[test]
fn different_payload_refused_without_write() {
    let sc = Scratch::new("conflict");
    let mut j = ImportJournal::open(&sc.journal()).unwrap();
    let s = j.begin_shoot(root(), false).unwrap();
    j.add_intent(s, 0, source(0), dest(0)).unwrap();
    let f = file_of(&j, s);
    let l = len(&f);
    assert!(matches!(
        j.add_intent(s, 0, source(1), dest(0)),
        Err(StoreError::PayloadConflict { entry: 0, .. })
    ));
    assert_eq!(len(&f), l);
    j.advance(
        s,
        0,
        StateDetail::Staged {
            len: 1,
            blake3: [1; 32],
        },
    )
    .unwrap();
    let l = len(&f);
    assert!(matches!(
        j.advance(
            s,
            0,
            StateDetail::Staged {
                len: 2,
                blake3: [1; 32]
            }
        ),
        Err(StoreError::PayloadConflict { entry: 0, .. })
    ));
    assert_eq!(len(&f), l);
}

#[test]
fn illegal_transition_refused_without_write() {
    let sc = Scratch::new("illegal");
    let mut j = ImportJournal::open(&sc.journal()).unwrap();
    let s = j.begin_shoot(root(), false).unwrap();
    j.add_intent(s, 0, source(0), dest(0)).unwrap();
    let f = file_of(&j, s);
    let l = len(&f);
    let err = j.advance(s, 0, StateDetail::Verified).unwrap_err();
    assert!(matches!(
        err,
        StoreError::IllegalTransition {
            entry: 0,
            from: Some(ImportState::Intent),
            to: ImportState::Verified,
            ..
        }
    ));
    assert!(matches!(
        j.advance(s, 5, StateDetail::Verified),
        Err(StoreError::IllegalTransition { from: None, .. })
    ));
    assert_eq!(len(&f), l);
}

#[test]
fn seal_count_mismatch_refused() {
    let sc = Scratch::new("seal");
    let mut j = ImportJournal::open(&sc.journal()).unwrap();
    let s = j.begin_shoot(root(), false).unwrap();
    j.add_intent(s, 0, source(0), dest(0)).unwrap();
    let f = file_of(&j, s);
    let l = len(&f);
    assert!(matches!(
        j.seal(s, 2),
        Err(StoreError::CountMismatch {
            sealed: 2,
            intents: 1,
            ..
        })
    ));
    assert_eq!(len(&f), l);
    j.seal(s, 1).unwrap();
    assert!(matches!(j.seal(s, 3), Err(StoreError::Sealed(_))));
}

#[test]
fn intent_after_seal_refused() {
    let sc = Scratch::new("afterseal");
    let mut j = ImportJournal::open(&sc.journal()).unwrap();
    let s = sealed_shoot(&mut j, 1);
    let f = file_of(&j, s);
    let l = len(&f);
    assert!(matches!(
        j.add_intent(s, 1, source(1), dest(1)),
        Err(StoreError::Sealed(_))
    ));
    assert_eq!(len(&f), l);
}

#[test]
fn cancel_moves_non_terminal_and_keeps_cataloged() {
    let sc = Scratch::new("cancel");
    let mut j = ImportJournal::open(&sc.journal()).unwrap();
    let s = sealed_shoot(&mut j, 3);
    walk_to_cataloged(&mut j, s, 0);
    j.advance(
        s,
        1,
        StateDetail::Staged {
            len: 1,
            blake3: [0; 32],
        },
    )
    .unwrap();
    j.cancel(s).unwrap();
    let v = j.view(s).unwrap();
    assert_eq!(
        v.entries,
        vec![
            ImportState::Cataloged,
            ImportState::Cancelled,
            ImportState::Cancelled
        ]
    );
    let f = file_of(&j, s);
    let l = len(&f);
    j.cancel(s).unwrap();
    assert_eq!(len(&f), l);
}

#[test]
fn erase_eligible_only_when_all_cataloged() {
    let sc = Scratch::new("erase");
    let mut j = ImportJournal::open(&sc.journal()).unwrap();
    let s = sealed_shoot(&mut j, 2);
    assert!(!j.erase_eligible(s).unwrap());
    walk_to_cataloged(&mut j, s, 0);
    assert!(!j.erase_eligible(s).unwrap());
    walk_to_cataloged(&mut j, s, 1);
    assert!(j.erase_eligible(s).unwrap());
}

#[test]
fn torn_tail_reported_then_repaired_on_first_append() {
    let sc = Scratch::new("torn");
    let mut j = ImportJournal::open(&sc.journal()).unwrap();
    let s = j.begin_shoot(root(), false).unwrap();
    j.add_intent(s, 0, source(0), dest(0)).unwrap();
    let f = file_of(&j, s);
    let clean_len = len(&f);
    fs::OpenOptions::new()
        .append(true)
        .open(&f)
        .unwrap()
        .write_all(&[1, 2, 3])
        .unwrap();
    let before = fs::read(&f).unwrap();

    let mut r = ImportJournal::open(&sc.journal()).unwrap();
    let torn = r.torn_tails();
    assert_eq!(torn.len(), 1);
    assert_eq!(torn[0].0, s);
    assert_eq!(torn[0].1.offset, clean_len);
    assert_eq!(torn[0].1.bytes, 3);
    assert_eq!(fs::read(&f).unwrap(), before);

    r.advance(
        s,
        0,
        StateDetail::Staged {
            len: 1,
            blake3: [2; 32],
        },
    )
    .unwrap();
    let again = ImportJournal::open(&sc.journal()).unwrap();
    assert!(again.torn_tails().is_empty());
    assert_eq!(again.records(s).unwrap(), r.records(s).unwrap());
    assert_eq!(again.records(s).unwrap().len(), 3);
}

#[test]
fn version_too_new_refused_and_untouched() {
    let sc = Scratch::new("version");
    let mut j = ImportJournal::open(&sc.journal()).unwrap();
    let s = j.begin_shoot(root(), false).unwrap();
    let f = file_of(&j, s);
    let mut bytes = fs::read(&f).unwrap();
    bytes[8] = 2;
    fs::write(&f, &bytes).unwrap();
    let err = ImportJournal::open(&sc.journal()).err().unwrap();
    assert!(matches!(
        err,
        StoreError::Journal(JournalError::VersionTooNew { found: 2, .. })
    ));
    assert_eq!(fs::read(&f).unwrap(), bytes);
}

#[test]
fn retire_refuses_non_terminal_and_deletes_terminal() {
    let sc = Scratch::new("retire");
    let mut j = ImportJournal::open(&sc.journal()).unwrap();
    let s = sealed_shoot(&mut j, 2);
    j.fail(s, 0, FailReason::SourceMissing, None).unwrap();
    let f = file_of(&j, s);
    assert!(matches!(
        j.retire(s),
        Err(StoreError::NotTerminal { entry: 1, .. })
    ));
    assert!(f.exists());
    j.advance(s, 1, StateDetail::Duplicate { photo_id: 9 })
        .unwrap();
    j.retire(s).unwrap();
    assert!(!f.exists());
    assert!(j.shoots().is_empty());
    assert!(matches!(j.view(s), Err(StoreError::UnknownShoot(_))));
}

#[test]
fn begin_shoot_ids_differ() {
    let sc = Scratch::new("ids");
    let mut j = ImportJournal::open(&sc.journal()).unwrap();
    let mut ids = std::collections::BTreeSet::new();
    for _ in 0..100 {
        ids.insert(j.begin_shoot(root(), false).unwrap());
    }
    assert_eq!(ids.len(), 100);
    assert_eq!(j.shoots().len(), 100);
    let mut raw = std::collections::BTreeSet::new();
    for _ in 0..100 {
        raw.insert(new_shoot_id());
    }
    assert_eq!(raw.len(), 100);
}

#[test]
fn cataloged_fails_only_with_erase_refusal_reasons() {
    let sc = Scratch::new("cataloged-fail");
    let mut j = ImportJournal::open(&sc.journal()).unwrap();
    let s = sealed_shoot(&mut j, 1);
    walk_to_cataloged(&mut j, s, 0);
    let f = file_of(&j, s);
    let before = fs::read(&f).unwrap();
    for reason in FailReason::ALL {
        if matches!(
            reason,
            FailReason::EraseSourceChanged
                | FailReason::EraseDestinationMissing
                | FailReason::EraseDestinationChanged
        ) {
            continue;
        }
        let by_fail = j.fail(s, 0, reason, None);
        let by_advance = j.advance(s, 0, StateDetail::Failed { reason, text: None });
        for got in [by_fail, by_advance] {
            assert!(
                matches!(
                    got,
                    Err(StoreError::IllegalTransition {
                        from: Some(ImportState::Cataloged),
                        to: ImportState::Failed,
                        ..
                    })
                ),
                "{reason:?}: {got:?}"
            );
        }
        assert_eq!(fs::read(&f).unwrap(), before, "{reason:?} wrote");
    }

    let reason = FailReason::EraseDestinationChanged;
    j.fail(s, 0, reason, Some("changed".into())).unwrap();
    let want = StateDetail::Failed {
        reason,
        text: Some("changed".into()),
    };
    assert_eq!(j.latest_detail(s, 0).unwrap(), Some(want.clone()));
    let l = len(&f);
    j.fail(s, 0, reason, Some("changed".into())).unwrap();
    assert_eq!(len(&f), l, "an identical repeat is a no-op");
    assert!(!j.erase_eligible(s).unwrap());
    drop(j);
    let j = ImportJournal::open(&sc.journal()).unwrap();
    assert_eq!(j.latest_detail(s, 0).unwrap(), Some(want));
}

#[test]
fn erase_source_changed_round_trips_as_code_7() {
    let r = FailReason::EraseSourceChanged;
    assert_eq!((r.code(), r.token()), (7, "erase_source_changed"));
    assert_eq!(FailReason::from_code(7), Some(r));
}

#[test]
fn erase_destination_reasons_round_trip_as_codes_8_and_9() {
    let missing = FailReason::EraseDestinationMissing;
    assert_eq!(
        (missing.code(), missing.token()),
        (8, "erase_destination_missing")
    );
    assert_eq!(FailReason::from_code(8), Some(missing));
    let changed = FailReason::EraseDestinationChanged;
    assert_eq!(
        (changed.code(), changed.token()),
        (9, "erase_destination_changed")
    );
    assert_eq!(FailReason::from_code(9), Some(changed));
}
