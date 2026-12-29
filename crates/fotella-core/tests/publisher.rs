//! The governed file publisher (`fotella_core::durable::publish_new_verified`):
//! the happy path, every failure branch, the sweep, and kill-and-restart at
//! each checkpoint with a real abort.

use std::cell::Cell;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use fotella_core::durable::{
    is_output_staging_name, publish_new_verified, publish_new_verified_with,
    retry_sharing_violation, sweep_output_stages, with_publish_faults, Durability,
    PublishCheckpoint, PublishError, PublishFault, PublishHooks, Published, WriteFault,
    PUBLISH_SCRATCH_BYTES, RENAME_SHARING_RETRIES,
};
use fotella_core::{CancelToken, MemoryGovernor};

use PublishCheckpoint as Cp;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn tmp(name: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "fotella-publisher-{}-{name}-{n}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn gov() -> MemoryGovernor {
    MemoryGovernor::new(64 << 20).unwrap()
}

fn payload(len: usize) -> Vec<u8> {
    (0..len).map(|i| b'a' + (i % 23) as u8).collect()
}

fn stages(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| is_output_staging_name(n))
        .collect();
    v.sort();
    v
}

/// No stage remains and `dest` is absent.
fn assert_nothing(dir: &Path, dest: &Path) {
    assert_eq!(stages(dir), Vec::<String>::new(), "a stage remains");
    assert!(!dest.exists(), "dest exists");
}

fn at<'a>(f: impl FnMut(Cp, &Path) -> Option<PublishFault> + 'a) -> PublishHooks<'a> {
    PublishHooks {
        at: Box::new(f),
        ..PublishHooks::none()
    }
}

fn fault_at<'a>(cp: Cp, fault: PublishFault) -> PublishHooks<'a> {
    at(move |c, _| (c == cp).then_some(fault))
}

type R = Result<Published<u32>, PublishError<io::Error>>;

/// Publish `bytes` with `hooks` and a validator that reads to the end.
fn run(dest: &Path, bytes: &[u8], cancel: &CancelToken, hooks: PublishHooks<'_>) -> R {
    publish_new_verified_with(
        dest,
        7,
        &gov(),
        cancel,
        |w| {
            w.write_all(bytes)?;
            Ok(7)
        },
        |r| {
            let mut sink = Vec::new();
            r.read_to_end(&mut sink).map_err(|e| e.to_string())?;
            Ok(())
        },
        hooks,
    )
}

fn plain(dest: &Path, bytes: &[u8]) -> R {
    run(dest, bytes, &CancelToken::new(), PublishHooks::none())
}

#[test]
fn publish_succeeds_confirmed() {
    let dir = tmp("ok");
    let dest = dir.join("out.bin");
    let bytes = payload(3 * (1 << 20) + 17);
    let p = plain(&dest, &bytes).unwrap();
    assert_eq!(p.durability, Durability::Confirmed);
    assert_eq!(p.value, 7);
    assert_eq!(p.path, dest);
    assert_eq!(p.len, bytes.len() as u64);
    assert_eq!(p.blake3, *blake3::hash(&bytes).as_bytes());
    assert_eq!(std::fs::read(&dest).unwrap(), bytes);
    assert_eq!(stages(&dir), Vec::<String>::new());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn publish_empty_payload() {
    let dir = tmp("empty");
    let dest = dir.join("out.bin");
    let p = plain(&dest, b"").unwrap();
    assert_eq!(p.len, 0);
    assert_eq!(p.blake3, *blake3::hash(b"").as_bytes());
    assert_eq!(std::fs::read(&dest).unwrap(), b"");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn existing_destination_is_refused_early() {
    let dir = tmp("exists");
    let dest = dir.join("out.bin");
    std::fs::write(&dest, b"occupant").unwrap();
    let r = run(
        &dest,
        b"new",
        &CancelToken::new(),
        at(|_, _| panic!("no checkpoint should fire")),
    );
    assert!(matches!(r, Err(PublishError::DestinationExists(ref p)) if *p == dest));
    assert_eq!(std::fs::read(&dest).unwrap(), b"occupant");
    assert_eq!(stages(&dir), Vec::<String>::new());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn destination_appearing_before_rename_is_not_replaced() {
    let dir = tmp("racer");
    let dest = dir.join("out.bin");
    let racer = dest.clone();
    let hooks = at(move |cp, _| {
        if cp == Cp::BeforeRename {
            std::fs::write(&racer, b"racer").unwrap();
        }
        None
    });
    let r = run(&dest, b"mine", &CancelToken::new(), hooks);
    assert!(
        matches!(r, Err(PublishError::DestinationExists(ref p)) if *p == dest),
        "{r:?}"
    );
    assert_eq!(std::fs::read(&dest).unwrap(), b"racer");
    assert_eq!(stages(&dir), Vec::<String>::new());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn short_writes_still_reach_the_right_bytes_and_hash() {
    let dir = tmp("short");
    let dest = dir.join("out.bin");
    let bytes = payload(1000);
    let calls = Cell::new(0u32);
    let hooks = PublishHooks {
        write: Box::new(|_| {
            calls.set(calls.get() + 1);
            WriteFault::Short(3)
        }),
        ..PublishHooks::none()
    };
    let p = run(&dest, &bytes, &CancelToken::new(), hooks).unwrap();
    assert!(
        calls.get() >= 334,
        "write_all must have looped, saw {}",
        calls.get()
    );
    assert_eq!(p.len, 1000);
    assert_eq!(p.blake3, *blake3::hash(&bytes).as_bytes());
    assert_eq!(std::fs::read(&dest).unwrap(), bytes);
    assert_eq!(stages(&dir), Vec::<String>::new());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn write_failure_after_a_partial_write_leaves_nothing() {
    let dir = tmp("write-fail");
    let dest = dir.join("out.bin");
    let n = Cell::new(0u32);
    let hooks = PublishHooks {
        write: Box::new(|_| {
            n.set(n.get() + 1);
            if n.get() == 1 {
                WriteFault::Pass
            } else {
                WriteFault::Fail(io::ErrorKind::StorageFull)
            }
        }),
        ..PublishHooks::none()
    };
    let r = publish_new_verified_with(
        &dest,
        1,
        &gov(),
        &CancelToken::new(),
        |w| {
            w.write_all(b"first")?;
            w.write_all(b"second")?;
            Ok::<_, io::Error>(())
        },
        |_| Ok(()),
        hooks,
    );
    match r {
        Err(PublishError::Write(e)) => assert_eq!(e.kind(), io::ErrorKind::StorageFull),
        other => panic!("{other:?}"),
    }
    assert_nothing(&dir, &dest);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn writer_closure_error_is_returned_and_cleaned_up() {
    let dir = tmp("closure-err");
    let dest = dir.join("out.bin");
    let r = publish_new_verified_with(
        &dest,
        1,
        &gov(),
        &CancelToken::new(),
        |w| {
            w.write_all(b"abc")?;
            Err::<(), _>(io::Error::new(
                io::ErrorKind::InvalidData,
                "encoder said no",
            ))
        },
        |_| Ok(()),
        PublishHooks::none(),
    );
    match r {
        Err(PublishError::Write(e)) => assert_eq!(e.kind(), io::ErrorKind::InvalidData),
        other => panic!("{other:?}"),
    }
    assert_nothing(&dir, &dest);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn flush_fault_is_a_flush_error() {
    let dir = tmp("flush");
    let dest = dir.join("out.bin");
    let r = run(
        &dest,
        b"data",
        &CancelToken::new(),
        fault_at(Cp::Written, PublishFault::Io(io::ErrorKind::Other)),
    );
    assert!(matches!(r, Err(PublishError::Flush(_))), "{r:?}");
    assert_nothing(&dir, &dest);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn verify_read_fault_is_a_verify_error_not_a_mismatch() {
    let dir = tmp("verify");
    let dest = dir.join("out.bin");
    let r = run(
        &dest,
        b"data",
        &CancelToken::new(),
        fault_at(Cp::Flushed, PublishFault::Io(io::ErrorKind::Other)),
    );
    assert!(matches!(r, Err(PublishError::Verify(_))), "{r:?}");
    assert_nothing(&dir, &dest);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bytes_changed_on_the_device_are_a_mismatch() {
    let dir = tmp("mismatch");
    let dest = dir.join("out.bin");
    let hooks = at(|cp, stage| {
        if cp == Cp::Flushed {
            let mut f = std::fs::OpenOptions::new().write(true).open(stage).unwrap();
            f.seek(SeekFrom::Start(0)).unwrap();
            f.write_all(b"Z").unwrap();
            f.sync_all().unwrap();
        }
        None
    });
    let r = run(&dest, b"abcdef", &CancelToken::new(), hooks);
    assert!(matches!(r, Err(PublishError::BytesMismatch)), "{r:?}");
    assert_nothing(&dir, &dest);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn validator_rejection_is_validate() {
    let dir = tmp("reject");
    let dest = dir.join("out.bin");
    let r: R = publish_new_verified_with(
        &dest,
        1,
        &gov(),
        &CancelToken::new(),
        |w| w.write_all(b"abc").map(|_| 1),
        |_| Err("not a picture".to_string()),
        PublishHooks::none(),
    );
    assert!(
        matches!(r, Err(PublishError::Validate(ref s)) if s == "not a picture"),
        "{r:?}"
    );
    assert_nothing(&dir, &dest);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn validator_can_reread_and_only_rewind() {
    let dir = tmp("reread");
    let dest = dir.join("out.bin");
    let bytes = payload((1 << 20) + 5000);
    let expected = bytes.clone();
    let r: R = publish_new_verified_with(
        &dest,
        1,
        &gov(),
        &CancelToken::new(),
        |w| w.write_all(&bytes).map(|_| 1),
        |r| {
            let mut first = Vec::new();
            r.read_to_end(&mut first).map_err(|e| e.to_string())?;
            if first != expected {
                return Err("first pass differs".into());
            }
            if r.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())? != 0 {
                return Err("rewind did not return 0".into());
            }
            let mut second = Vec::new();
            r.read_to_end(&mut second).map_err(|e| e.to_string())?;
            if second != expected {
                return Err("second pass differs".into());
            }
            for to in [SeekFrom::Start(1), SeekFrom::Current(0), SeekFrom::End(0)] {
                match r.seek(to) {
                    Err(e) if e.kind() == io::ErrorKind::InvalidInput => {}
                    other => return Err(format!("{to:?} gave {other:?}")),
                }
            }
            Ok(())
        },
        PublishHooks::none(),
    );
    r.unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), expected);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn verified_fault_surfaces_as_validate_with_the_io_text() {
    let dir = tmp("verified");
    let dest = dir.join("out.bin");
    let hooks = fault_at(Cp::Verified, PublishFault::Io(io::ErrorKind::Other));
    let r = run(&dest, b"data", &CancelToken::new(), hooks);
    match r {
        Err(PublishError::Validate(s)) => {
            assert!(s.contains("injected fault after Verified"), "{s}")
        }
        other => panic!("{other:?}"),
    }
    assert_nothing(&dir, &dest);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn validated_fault_is_a_publish_error() {
    let dir = tmp("validated-fault");
    let dest = dir.join("out.bin");
    let r = run(
        &dest,
        b"data",
        &CancelToken::new(),
        fault_at(Cp::Validated, PublishFault::Io(io::ErrorKind::Other)),
    );
    assert!(matches!(r, Err(PublishError::Publish(_))), "{r:?}");
    assert_nothing(&dir, &dest);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn created_fault_is_a_stage_error() {
    let dir = tmp("created-fault");
    let dest = dir.join("out.bin");
    let r = run(
        &dest,
        b"data",
        &CancelToken::new(),
        fault_at(Cp::Created, PublishFault::Io(io::ErrorKind::Other)),
    );
    assert!(matches!(r, Err(PublishError::Stage(_))), "{r:?}");
    assert_nothing(&dir, &dest);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cancel_before_the_call_makes_nothing() {
    let dir = tmp("cancel-early");
    let dest = dir.join("out.bin");
    let cancel = CancelToken::new();
    cancel.cancel();
    let r = run(&dest, b"data", &cancel, PublishHooks::none());
    assert!(matches!(r, Err(PublishError::Cancelled)), "{r:?}");
    assert_eq!(
        std::fs::read_dir(&dir).unwrap().count(),
        0,
        "not even a stage"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cancel_at_validated_wins() {
    let dir = tmp("cancel-validated");
    let dest = dir.join("out.bin");
    let cancel = CancelToken::new();
    let c = cancel.clone();
    let hooks = at(move |cp, _| {
        if cp == Cp::Validated {
            c.cancel();
        }
        None
    });
    let r = run(&dest, b"data", &cancel, hooks);
    assert!(matches!(r, Err(PublishError::Cancelled)), "{r:?}");
    assert_nothing(&dir, &dest);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cancel_at_renamed_loses_and_publishes() {
    let dir = tmp("cancel-renamed");
    let dest = dir.join("out.bin");
    let cancel = CancelToken::new();
    let c = cancel.clone();
    let hooks = at(move |cp, _| {
        if cp == Cp::Renamed {
            c.cancel();
        }
        None
    });
    let p = run(&dest, b"data", &cancel, hooks).unwrap();
    assert_eq!(p.durability, Durability::Confirmed);
    assert_eq!(std::fs::read(&dest).unwrap(), b"data");
    assert_eq!(stages(&dir), Vec::<String>::new());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn renamed_fault_is_unconfirmed_with_the_file_present() {
    let dir = tmp("renamed-fault");
    let dest = dir.join("out.bin");
    let hooks = fault_at(Cp::Renamed, PublishFault::Io(io::ErrorKind::Other));
    let p = run(&dest, b"data", &CancelToken::new(), hooks).unwrap();
    match p.durability {
        Durability::Unconfirmed(why) => {
            assert!(why.contains("injected fault after Renamed"), "{why}")
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(std::fs::read(&dest).unwrap(), b"data");
    assert_eq!(stages(&dir), Vec::<String>::new());
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn unsupported_exclusive_rename_is_typed_and_never_written_directly() {
    for code in [libc::EINVAL, libc::ENOTSUP] {
        let dir = tmp("noexcl");
        let dest = dir.join("out.bin");
        let hooks = fault_at(Cp::BeforeRename, PublishFault::RawOs(code));
        let r = run(&dest, b"data", &CancelToken::new(), hooks);
        match r {
            Err(PublishError::NoExclusiveRename { path, source }) => {
                assert_eq!(path, dest);
                assert_eq!(source.raw_os_error(), Some(code));
            }
            other => panic!("code {code}: {other:?}"),
        }
        assert_nothing(&dir, &dest);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn other_rename_errors_are_publish() {
    let dir = tmp("rename-other");
    let dest = dir.join("out.bin");
    let hooks = fault_at(
        Cp::BeforeRename,
        PublishFault::Io(io::ErrorKind::PermissionDenied),
    );
    let r = run(&dest, b"data", &CancelToken::new(), hooks);
    assert!(
        matches!(r, Err(PublishError::Publish(ref e)) if e.kind() == io::ErrorKind::PermissionDenied),
        "{r:?}"
    );
    assert_nothing(&dir, &dest);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn memory_refusal_creates_no_stage() {
    let dir = tmp("memory");
    let dest = dir.join("out.bin");
    let small = MemoryGovernor::new(1024).unwrap();
    assert!(small.budget_bytes() < PUBLISH_SCRATCH_BYTES);
    let r: R = publish_new_verified_with(
        &dest,
        1,
        &small,
        &CancelToken::new(),
        |_| Ok(1),
        |_| Ok(()),
        PublishHooks::none(),
    );
    assert!(matches!(r, Err(PublishError::Memory(_))), "{r:?}");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    assert!(small.snapshot().is_settled());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn lease_is_released_after_success_and_after_failure() {
    let dir = tmp("lease");
    let g = gov();
    let ok = publish_new_verified_with(
        &dir.join("a.bin"),
        1,
        &g,
        &CancelToken::new(),
        |w| w.write_all(b"x").map(|_| ()),
        |_| Ok(()),
        PublishHooks::none(),
    );
    assert!(ok.is_ok());
    let snap = g.snapshot();
    assert!(snap.is_settled(), "{snap:?}");
    assert_eq!(snap.leases_opened, 1);
    assert_eq!(snap.peak_bytes, PUBLISH_SCRATCH_BYTES);
    let bad = publish_new_verified_with(
        &dir.join("b.bin"),
        1,
        &g,
        &CancelToken::new(),
        |w| w.write_all(b"x").map(|_| ()),
        |_| Err("no".to_string()),
        PublishHooks::none(),
    );
    assert!(bad.is_err());
    assert!(g.snapshot().is_settled());
    assert_eq!(g.snapshot().leases_opened, 2);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sharing_violation_retry_is_bounded() {
    // Succeeds on the fourth try.
    let tries = Cell::new(0u32);
    let r = retry_sharing_violation(
        || {
            tries.set(tries.get() + 1);
            if tries.get() < 4 {
                Err(io::Error::other("busy"))
            } else {
                Ok(())
            }
        },
        |_| true,
    );
    assert!(r.is_ok());
    assert_eq!(tries.get(), 4);

    // Never succeeds: the first try plus RENAME_SHARING_RETRIES more.
    let tries = Cell::new(0u32);
    let r = retry_sharing_violation(
        || {
            tries.set(tries.get() + 1);
            Err(io::Error::other("busy"))
        },
        |_| true,
    );
    assert_eq!(r.unwrap_err().to_string(), "busy");
    assert_eq!(tries.get(), 1 + RENAME_SHARING_RETRIES);

    // An error the classifier rejects is returned at once.
    let tries = Cell::new(0u32);
    let r = retry_sharing_violation(
        || {
            tries.set(tries.get() + 1);
            Err(io::Error::other("other"))
        },
        |_| false,
    );
    assert!(r.is_err());
    assert_eq!(tries.get(), 1);
}

#[test]
fn classifier_hook_drives_the_publisher_retry() {
    // The fault is not a real sharing violation on this OS; the hook says it
    // is, so the publisher retries through the same function and succeeds.
    let dir = tmp("retry-hook");
    let dest = dir.join("out.bin");
    let n = Cell::new(0u32);
    let hooks = PublishHooks {
        at: Box::new(|cp, _| {
            if cp == Cp::BeforeRename {
                n.set(n.get() + 1);
                if n.get() < 3 {
                    return Some(PublishFault::Io(io::ErrorKind::PermissionDenied));
                }
            }
            None
        }),
        sharing_violation: Box::new(|e| e.kind() == io::ErrorKind::PermissionDenied),
        ..PublishHooks::none()
    };
    let p = run(&dest, b"data", &CancelToken::new(), hooks).unwrap();
    assert_eq!(p.durability, Durability::Confirmed);
    assert_eq!(n.get(), 3);
    assert_eq!(std::fs::read(&dest).unwrap(), b"data");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sweep_removes_orphans_and_spares_everything_else() {
    let dir = tmp("sweep");
    let orphan = dir.join(".fotella-output-00000000deadbeef-00000042.part");
    let garbage = dir.join(".fotella-output-garbage.part");
    let normal = dir.join("photo.jpg");
    let dir_stage = dir.join(".fotella-output-0123456789abcdef-00000001.part");
    std::fs::write(&orphan, b"half a file").unwrap();
    std::fs::write(&garbage, b"x").unwrap();
    std::fs::write(&normal, b"y").unwrap();
    std::fs::create_dir(&dir_stage).unwrap();
    let report = sweep_output_stages(&dir);
    assert_eq!(report.removed, vec![orphan.clone()]);
    assert!(!orphan.exists());
    assert!(garbage.exists() && normal.exists());
    assert!(dir_stage.is_dir(), "a directory must not be removed");
    assert_eq!(report.left.len(), 1);
    assert_eq!(report.left[0].0, dir_stage);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sweep_on_an_unreadable_directory_reports_it() {
    let dir = tmp("sweep-missing");
    let gone = dir.join("nope");
    let report = sweep_output_stages(&gone);
    assert!(report.removed.is_empty());
    assert_eq!(report.left.len(), 1);
    assert_eq!(report.left[0].0, gone);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn publish_into_an_unreadable_folder_reports_a_stage_error_not_a_sweep_error() {
    let dir = tmp("no-folder");
    let dest = dir.join("missing-subdir").join("out.bin");
    let r = plain(&dest, b"data");
    assert!(matches!(r, Err(PublishError::Stage(_))), "{r:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sweep_spares_a_live_stage_held_by_a_running_publish() {
    // flock conflicts between distinct open file descriptions even inside one
    // process, so a sweep from a second thread is an honest stand-in for a
    // sweep from another process.
    let dir = tmp("sweep-live");
    let dest = dir.join("out.bin");
    let seen = std::sync::Mutex::new(None);
    let p = publish_new_verified_with(
        &dest,
        9,
        &gov(),
        &CancelToken::new(),
        |w| {
            w.write_all(b"in flight")?;
            let live = stages(&dir);
            assert_eq!(live.len(), 1);
            let report =
                std::thread::scope(|s| s.spawn(|| sweep_output_stages(&dir)).join().unwrap());
            let same_thread = sweep_output_stages(&dir);
            assert!(dir.join(&live[0]).exists(), "the live stage was removed");
            *seen.lock().unwrap() = Some((report, same_thread));
            Ok::<_, io::Error>(())
        },
        |_| Ok(()),
        PublishHooks::none(),
    )
    .unwrap();
    let (a, b) = seen.lock().unwrap().take().unwrap();
    for report in [a, b] {
        assert_eq!(
            report,
            Default::default(),
            "a live stage is skipped quietly"
        );
    }
    assert_eq!(std::fs::read(&p.path).unwrap(), b"in flight");
    assert_eq!(stages(&dir), Vec::<String>::new());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn publish_sweeps_an_orphan_and_reports_it() {
    let dir = tmp("publish-sweep");
    let orphan = dir.join(".fotella-output-00000000000000aa-00000007.part");
    std::fs::write(&orphan, b"leftover").unwrap();
    let p = plain(&dir.join("out.bin"), b"data").unwrap();
    assert_eq!(p.sweep.removed, vec![orphan.clone()]);
    assert!(!orphan.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn with_publish_faults_reaches_the_publisher_and_does_not_leak() {
    let dir = tmp("tls");
    let first = dir.join("first.bin");
    let hooks = fault_at(Cp::Written, PublishFault::Io(io::ErrorKind::Other));
    let r = with_publish_faults(hooks, || {
        publish_new_verified(
            &first,
            3,
            &gov(),
            &CancelToken::new(),
            |w| w.write_all(b"abc").map(|_| ()),
            |_| Ok(()),
        )
    });
    assert!(
        matches!(r, Err(PublishError::Flush(_))),
        "{:?}",
        r.map(|p| p.len)
    );
    assert_nothing(&dir, &first);

    // After the closure the hooks are gone.
    let second = dir.join("second.bin");
    let ok = publish_new_verified(
        &second,
        3,
        &gov(),
        &CancelToken::new(),
        |w| w.write_all(b"abc").map(|_| ()),
        |_| Ok(()),
    );
    assert!(ok.is_ok());

    // The explicit-hooks entry point ignores the thread-local.
    let third = dir.join("third.bin");
    let r = with_publish_faults(
        fault_at(Cp::Written, PublishFault::Io(io::ErrorKind::Other)),
        || plain(&third, b"abc"),
    );
    assert!(r.is_ok());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn nested_publish_inside_a_writer_does_not_double_borrow_the_hooks() {
    let dir = tmp("nested");
    let outer = dir.join("outer.bin");
    let inner = dir.join("inner.bin");
    let fired = std::rc::Rc::new(Cell::new(0u32));
    let fired_hook = std::rc::Rc::clone(&fired);
    let hooks = at(move |_, _| {
        fired_hook.set(fired_hook.get() + 1);
        None
    });
    let r = with_publish_faults(hooks, || {
        publish_new_verified(
            &outer,
            1,
            &gov(),
            &CancelToken::new(),
            |w| {
                w.write_all(b"outer")?;
                publish_new_verified(
                    &inner,
                    2,
                    &gov(),
                    &CancelToken::new(),
                    |w| w.write_all(b"inner").map(|_| ()),
                    |_| Ok(()),
                )
                .map_err(|e| io::Error::other(e.to_string()))?;
                Ok::<_, io::Error>(())
            },
            |_| Ok(()),
        )
    });
    assert!(r.is_ok(), "{:?}", r.map(|p| p.len));
    assert_eq!(fired.get(), 14, "seven checkpoints each, outer and inner");
    assert_eq!(std::fs::read(&outer).unwrap(), b"outer");
    assert_eq!(std::fs::read(&inner).unwrap(), b"inner");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn publish_error_displays_and_is_an_error() {
    fn takes_error<E: std::error::Error + 'static>(_: &PublishError<E>) {}
    let e: PublishError<io::Error> = PublishError::Validate("bad".into());
    takes_error(&e);
    assert!(e.to_string().contains("bad"));
    assert!(format!("{e:?}").contains("Validate"));
}

// ---------------------------------------------------------------------------
// Kill and restart: a re-exec child aborts at a checkpoint.
// ---------------------------------------------------------------------------

const CRASH_AT: &str = "FOTELLA_PUBLISH_CRASH_AT";
const CRASH_DIR: &str = "FOTELLA_PUBLISH_CRASH_DIR";
const CRASH_TEST: &str = "crash_restart_at_every_checkpoint";

const ALL: [(Cp, &str); 7] = [
    (Cp::Created, "Created"),
    (Cp::Written, "Written"),
    (Cp::Flushed, "Flushed"),
    (Cp::Verified, "Verified"),
    (Cp::Validated, "Validated"),
    (Cp::BeforeRename, "BeforeRename"),
    (Cp::Renamed, "Renamed"),
];

fn child_bytes() -> Vec<u8> {
    payload(300_000)
}

fn crash_child(name: &str, dir: &Path) -> ! {
    let target = ALL.iter().find(|(_, n)| *n == name).unwrap().0;
    let _ = run(
        &dir.join("out.bin"),
        &child_bytes(),
        &CancelToken::new(),
        fault_at(target, PublishFault::Crash),
    );
    // Reaching here means the abort never came.
    std::process::exit(3);
}

#[test]
fn crash_restart_at_every_checkpoint() {
    if let Some(name) = std::env::var_os(CRASH_AT) {
        let dir = PathBuf::from(std::env::var_os(CRASH_DIR).unwrap());
        crash_child(&name.to_string_lossy(), &dir);
    }
    for (_, name) in ALL {
        let dir = tmp(&format!("crash-{name}"));
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", CRASH_TEST, "--nocapture", "--test-threads=1"])
            .env(CRASH_AT, name)
            .env(CRASH_DIR, &dir)
            .output()
            .unwrap()
            .status;
        assert!(!status.success(), "{name}: the child did not die: {status}");
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            assert_eq!(status.signal(), Some(6), "{name}: not SIGABRT: {status}");
        }

        let dest = dir.join("out.bin");
        let left = stages(&dir);
        if name == "Renamed" {
            assert_eq!(
                std::fs::read(&dest).unwrap(),
                child_bytes(),
                "{name}: dest incomplete"
            );
            assert!(left.is_empty(), "{name}: stage remains {left:?}");
        } else {
            assert!(!dest.exists(), "{name}: dest exists before the rename");
            assert_eq!(
                left.len(),
                1,
                "{name}: expected exactly one stage, saw {left:?}"
            );
        }

        // Restart: a fresh publish into the folder sweeps the orphan.
        let second = dir.join("second.bin");
        let p = plain(&second, b"after the crash").unwrap();
        if name == "Renamed" {
            assert!(p.sweep.removed.is_empty(), "{name}: {:?}", p.sweep);
        } else {
            assert_eq!(p.sweep.removed, vec![dir.join(&left[0])], "{name}");
        }
        assert!(p.sweep.left.is_empty(), "{name}: {:?}", p.sweep);
        assert_eq!(std::fs::read(&second).unwrap(), b"after the crash");
        assert_eq!(stages(&dir), Vec::<String>::new(), "{name}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// ---------------------------------------------------------------------------
// exFAT: a volume without exclusive rename must be typed, not written through.
// ---------------------------------------------------------------------------

#[test]
#[ignore = "needs FOTELLA_PUBLISH_EXFAT_DIR pointing at a mounted exFAT folder"]
fn exfat_publish_succeeds_or_is_typed() {
    let Some(dir) = std::env::var_os("FOTELLA_PUBLISH_EXFAT_DIR") else {
        println!("EXFAT: FOTELLA_PUBLISH_EXFAT_DIR not set; nothing to do");
        return;
    };
    let dir = PathBuf::from(dir);
    let dest = dir.join(format!("fotella-publish-{}.bin", std::process::id()));
    let bytes = payload(100_000);
    match plain(&dest, &bytes) {
        Ok(p) => {
            assert_eq!(std::fs::read(&dest).unwrap(), bytes);
            println!(
                "EXFAT: published, durability {:?}, sweep {:?}",
                p.durability, p.sweep
            );
            std::fs::remove_file(&dest).unwrap();
        }
        Err(PublishError::NoExclusiveRename { path, source }) => {
            assert!(!dest.exists(), "no direct write may appear");
            assert_eq!(stages(&dir), Vec::<String>::new());
            println!(
                "EXFAT: typed NoExclusiveRename at {}: {source}",
                path.display()
            );
        }
        Err(other) => panic!("EXFAT: unexpected {other:?}"),
    }
    assert_eq!(stages(&dir), Vec::<String>::new());
}
