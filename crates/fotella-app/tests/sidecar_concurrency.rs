//! WI-08: every read-modify-write of a folder's `.fotella.ini` is serialized
//! by the sidecar module's folder lock, in one process and across processes.
//!
//! The cross-process test re-executes this test binary with a role variable,
//! as crates/fotella-edit/tests/increment7_budget.rs does: each role is a
//! `#[test]` that returns at once unless its role is set.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use fotella_app::edits::SidecarEdits;
use fotella_app::metadata::SidecarMetadata;
use fotella_app::sidecar::{self, SidecarLockError, FOTELLA_SIDECAR};
use fotella_catalog::{CatalogIndex, DurableMetadata};
use fotella_core::MemoryGovernor;
use fotella_edit::{EditStack, Op, OpKind};
use fotella_ui::edit::EditStore;

const ROLE: &str = "FOTELLA_WI08_ROLE";
const DIR: &str = "FOTELLA_WI08_DIR";
const PHOTO: &str = "FOTELLA_WI08_PHOTO";
/// Saves per child per round.
const CHILD_SAVES: u32 = 20;

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("fotella-wi08-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

fn photo(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, b"not an image; only the name matters here").unwrap();
    p
}

fn edits() -> SidecarEdits {
    SidecarEdits::with_governor(MemoryGovernor::new(1 << 28).unwrap())
}

fn metadata(index_dir: &Path) -> SidecarMetadata {
    SidecarMetadata::new(CatalogIndex::open(index_dir.join("index.db")).unwrap(), None)
}

/// A non-zero exposure for iteration `i` (zero is the identity, not stored).
fn exposure(i: u32) -> f32 {
    ((i % 300) + 1) as f32 * 0.01
}

fn stack_of(value: f32) -> EditStack {
    let mut s = EditStack::new();
    s.set(Op::Exposure(value)).unwrap();
    s
}

fn exposure_on_disk(store: &SidecarEdits, photo: &Path) -> Option<f32> {
    match store.load(photo).unwrap().get(OpKind::Exposure) {
        Some(Op::Exposure(v)) => Some(v),
        _ => None,
    }
}

fn close(a: Option<f32>, b: f32) -> bool {
    a.is_some_and(|a| (a - b).abs() < 1e-6)
}

/// Re-run this binary as `role` for `photo` in `dir`.
fn child(role: &str, test: &str, dir: &Path, photo: &str) -> Command {
    let mut c = Command::new(std::env::current_exe().unwrap());
    c.args(["--exact", test, "--nocapture", "--test-threads=1"])
        .env(ROLE, role)
        .env(DIR, dir)
        .env(PHOTO, photo)
        .stdout(std::process::Stdio::null());
    c
}

#[test]
fn star_and_edit_interleaved_both_survive() {
    let dir = scratch("interleave");
    let index_dir = scratch("interleave-index");
    let a = photo(&dir, "a.jpg");
    let b = photo(&dir, "b.jpg");
    let meta = Arc::new(metadata(&index_dir));
    let store = Arc::new(edits());
    const N: u32 = 500;

    let (m, pa) = (meta.clone(), a.clone());
    let stars = std::thread::spawn(move || {
        for i in 0..N {
            if i > 0 {
                let got = m.read(&pa).unwrap();
                assert_eq!(got.caption.as_deref(), Some(format!("c{}", i - 1).as_str()), "i={i}");
                assert_eq!(got.star, Some((i - 1).is_multiple_of(2)), "i={i}");
            }
            let change = DurableMetadata {
                star: Some(i.is_multiple_of(2)),
                caption: Some(format!("c{i}")),
                ..DurableMetadata::default()
            };
            m.write(&pa, &change).unwrap();
        }
    });
    let (s, pb) = (store.clone(), b.clone());
    let saves = std::thread::spawn(move || {
        for i in 0..N {
            if i > 0 {
                let got = exposure_on_disk(&s, &pb);
                assert!(close(got, exposure(i - 1)), "i={i}: {got:?}");
            }
            s.save(&pb, &stack_of(exposure(i))).unwrap();
        }
    });
    stars.join().unwrap();
    saves.join().unwrap();

    let last = N - 1;
    let fresh = edits();
    assert!(close(exposure_on_disk(&fresh, &b), exposure(last)));
    let m = meta.read(&a).unwrap();
    assert_eq!(m.caption.as_deref(), Some(format!("c{last}").as_str()));
    assert_eq!(m.star, Some(last.is_multiple_of(2)));
    assert!(dir.join(format!("{FOTELLA_SIDECAR}.lock")).exists());
    std::fs::remove_dir_all(&dir).unwrap();
    std::fs::remove_dir_all(&index_dir).unwrap();
}

/// Child role: save this photo's record `CHILD_SAVES` times, checking before
/// each save that the previous one is still on disk.
#[test]
fn child_role_writer() {
    if std::env::var(ROLE).as_deref() != Ok("writer") {
        return;
    }
    let dir = PathBuf::from(std::env::var_os(DIR).unwrap());
    let photo = dir.join(std::env::var(PHOTO).unwrap());
    let store = edits();
    for i in 0..CHILD_SAVES {
        if i > 0 {
            let got = exposure_on_disk(&store, &photo);
            assert!(close(got, exposure(i)), "{}: lost save {i}: {got:?}", photo.display());
        }
        store.save(&photo, &stack_of(exposure(i + 1))).unwrap();
    }
}

#[test]
fn two_processes_save_different_photos_in_one_folder() {
    for round in 0..50 {
        let dir = scratch(&format!("two-proc-{round}"));
        let a = photo(&dir, "a.jpg");
        let b = photo(&dir, "b.jpg");
        let mut ca = child("writer", "child_role_writer", &dir, "a.jpg")
            .spawn()
            .unwrap();
        let mut cb = child("writer", "child_role_writer", &dir, "b.jpg")
            .spawn()
            .unwrap();
        assert!(ca.wait().unwrap().success(), "round {round}: child a failed");
        assert!(cb.wait().unwrap().success(), "round {round}: child b failed");
        let store = edits();
        let want = exposure(CHILD_SAVES);
        assert!(close(exposure_on_disk(&store, &a), want), "round {round}: a");
        assert!(close(exposure_on_disk(&store, &b), want), "round {round}: b");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

/// Child role: sleep, as a live peer process.
#[test]
fn child_role_sleeper() {
    if std::env::var(ROLE).as_deref() == Ok("sleeper") {
        std::thread::sleep(Duration::from_secs(60));
    }
}

/// Kills the sleeping child when the test ends, panics included.
struct Reap(std::process::Child);

impl Drop for Reap {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn stale_temp_cleanup_spares_a_live_peer() {
    let dir = scratch("stale");
    let host = sidecar::host_name();
    let live = Reap(
        child("sleeper", "child_role_sleeper", &dir, "")
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    // A process that has exited: its PID is dead.
    let mut done = child("none", "child_role_sleeper", &dir, "")
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let dead_pid = done.id();
    assert!(done.wait().unwrap().success());

    let name = |host: &str, pid: u32| format!("{FOTELLA_SIDECAR}.{host}.{pid}-0.tmp");
    let live_tmp = dir.join(name(host, live.0.id()));
    let dead_tmp = dir.join(name(host, dead_pid));
    let foreign_fresh = dir.join(name("other-host-wi08", 4242));
    let foreign_old = dir.join(name("other-host-wi08", 4343));
    for p in [&live_tmp, &dead_tmp, &foreign_fresh, &foreign_old] {
        std::fs::write(p, "staged").unwrap();
    }
    let eleven_minutes_ago = SystemTime::now() - Duration::from_secs(11 * 60);
    std::fs::File::options()
        .write(true)
        .open(&foreign_old)
        .unwrap()
        .set_modified(eleven_minutes_ago)
        .unwrap();

    sidecar::remove_stale_temps(&dir).unwrap();
    assert!(live_tmp.exists(), "a live peer's temp file is kept");
    assert!(!dead_tmp.exists(), "a dead process's temp file is removed");
    assert!(foreign_fresh.exists(), "a fresh temp file of another host is kept");
    assert!(!foreign_old.exists(), "an old temp file of another host is removed");
    drop(live);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn lock_timeout_returns_folder_busy_and_writes_nothing() {
    let dir = scratch("busy");
    let index_dir = scratch("busy-index");
    let a = photo(&dir, "a.jpg");
    let b = photo(&dir, "b.jpg");
    let meta = metadata(&index_dir);
    let store = edits();
    meta.write(
        &a,
        &DurableMetadata {
            caption: Some("before".into()),
            ..DurableMetadata::default()
        },
    )
    .unwrap();
    let target = dir.join(FOTELLA_SIDECAR);
    let before = std::fs::read(&target).unwrap();

    // Another holder: a separate handle on the lock file, locked.
    let lock_path = dir.join(format!("{FOTELLA_SIDECAR}.lock"));
    let held = std::fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .unwrap();
    held.lock().unwrap();

    let short = Duration::from_millis(200);
    let typed = sidecar::with_lock_deadline(short, || sidecar::try_with_file_lock(&target, |_| ()));
    assert!(
        matches!(typed, Err(SidecarLockError::FolderBusy { .. })),
        "{typed:?}"
    );
    let err = sidecar::with_lock_deadline(short, || {
        meta.write(
            &a,
            &DurableMetadata {
                caption: Some("after".into()),
                ..DurableMetadata::default()
            },
        )
    })
    .unwrap_err();
    assert!(sidecar::is_folder_busy(&err), "{err}");
    let err = sidecar::with_lock_deadline(short, || store.save(&b, &stack_of(1.0))).unwrap_err();
    assert!(sidecar::is_folder_busy(&err), "{err}");
    assert_eq!(std::fs::read(&target).unwrap(), before, "nothing was written");
    let temps = std::fs::read_dir(&dir)
        .unwrap()
        .filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().ends_with(".tmp"))
        .count();
    assert_eq!(temps, 0, "no temp file was staged");

    // Released, the same write goes through.
    held.unlock().unwrap();
    drop(held);
    store.save(&b, &stack_of(1.0)).unwrap();
    assert!(close(exposure_on_disk(&store, &b), 1.0));
    // The lock file is never deleted: it is there after the write completed
    // and its guard dropped, and after a guard dropped with no write.
    assert!(lock_path.exists(), "the lock file persists after a write");
    sidecar::try_with_file_lock(&target, |_| ()).unwrap();
    assert!(lock_path.exists(), "the lock file persists after a guard drops");
    std::fs::remove_dir_all(&dir).unwrap();
    std::fs::remove_dir_all(&index_dir).unwrap();
}

/// A peer that takes the folder lock again the moment it releases it must not
/// starve a waiting writer past its deadline: the in-process lock is FIFO.
#[test]
fn a_waiting_writer_is_not_starved_by_a_busy_peer() {
    let dir = scratch("starve");
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let holders: Vec<_> = (0..HOLDERS)
        .map(|_| {
            let (dir, stop) = (dir.clone(), stop.clone());
            std::thread::spawn(move || {
                let start = std::time::Instant::now();
                while !stop.load(std::sync::atomic::Ordering::Relaxed)
                    && start.elapsed() < Duration::from_secs(3)
                {
                    sidecar::with_folder_lock(&dir, |_| {
                        std::thread::sleep(Duration::from_millis(1));
                        Ok(())
                    })
                    .unwrap();
                }
            })
        })
        .collect();
    std::thread::sleep(Duration::from_millis(50));
    let mut failure = None;
    for i in 0..20 {
        let got = sidecar::with_lock_deadline(Duration::from_secs(1), || {
            sidecar::with_folder_lock(&dir, |_| Ok(()))
        });
        if let Err(e) = got {
            failure = Some(format!("attempt {i}: {e}"));
            break;
        }
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    for h in holders {
        h.join().unwrap();
    }
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(failure.is_none(), "{}", failure.unwrap_or_default());
}

/// Busy peers in `a_waiting_writer_is_not_starved_by_a_busy_peer`.
const HOLDERS: usize = 1;

/// Detaches the exFAT image when the test ends, panics included.
struct Detach(PathBuf);

impl Drop for Detach {
    fn drop(&mut self) {
        let _ = Command::new("hdiutil")
            .args(["detach", "-force"])
            .arg(&self.0)
            .output();
    }
}

/// The fallback, forced through the test seam on every platform, then on a
/// real exFAT volume on macOS, where what `File::try_lock` returns is printed.
#[test]
fn exfat_without_advisory_lock_falls_back_to_in_process() {
    let dir = scratch("fallback");
    let target = dir.join(FOTELLA_SIDECAR);
    let cross = sidecar::with_os_lock_unsupported(|| {
        sidecar::try_with_file_lock(&target, |g| {
            g.commit("[fotella.edit:a.jpg]\nexposure=1\n", &sidecar::no_fault)
                .unwrap();
            g.cross_process()
        })
    })
    .unwrap();
    assert!(!cross, "the forced fallback holds the in-process lock only");
    assert!(
        !sidecar::cross_process_unsupported_roots().is_empty(),
        "the fallback is recorded for its root"
    );
    std::fs::remove_dir_all(&dir).unwrap();

    if !cfg!(target_os = "macos") {
        println!("SKIP: the exFAT image needs hdiutil (macOS)");
        return;
    }
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-scratch");
    std::fs::create_dir_all(&base).unwrap();
    let base = base.canonicalize().unwrap();
    let image = base.join(format!("wi08-exfat-{}.dmg", std::process::id()));
    let mount = base.join(format!("wi08-exfat-{}", std::process::id()));
    let _ = std::fs::remove_file(&image);
    std::fs::create_dir_all(&mount).unwrap();
    let made = Command::new("hdiutil")
        .args(["create", "-size", "20m", "-fs", "ExFAT", "-volname", "FOTWI08"])
        .arg(&image)
        .output();
    match &made {
        Ok(o) if o.status.success() => {}
        other => {
            println!("SKIP: hdiutil create failed: {other:?}");
            return;
        }
    }
    let attached = Command::new("hdiutil")
        .args(["attach", "-nobrowse", "-mountpoint"])
        .arg(&mount)
        .arg(&image)
        .output();
    match &attached {
        Ok(o) if o.status.success() => {}
        other => {
            println!("SKIP: hdiutil attach failed: {other:?}");
            let _ = std::fs::remove_file(&image);
            return;
        }
    }
    let _detach = Detach(mount.clone());

    let probe = std::fs::File::create(mount.join("probe.lock")).unwrap();
    let raw = probe.try_lock();
    println!("exFAT File::try_lock returned: {raw:?}");
    let unsupported = matches!(&raw, Err(std::fs::TryLockError::Error(_)));
    drop(probe);

    let index_dir = scratch("exfat-index");
    let meta = metadata(&index_dir);
    let a = photo(&mount, "a.jpg");
    let b = photo(&mount, "b.jpg");
    meta.write(
        &a,
        &DurableMetadata {
            star: Some(true),
            ..DurableMetadata::default()
        },
    )
    .unwrap();
    let store = edits();
    store.save(&b, &stack_of(0.5)).unwrap();
    assert_eq!(meta.read(&a).unwrap().star, Some(true));
    assert!(close(exposure_on_disk(&store, &b), 0.5));
    let cross = sidecar::try_with_file_lock(&mount.join(FOTELLA_SIDECAR), |g| g.cross_process())
        .unwrap();
    println!("exFAT folder lock cross_process = {cross}");
    assert_eq!(cross, !unsupported);
    if unsupported {
        let roots = sidecar::cross_process_unsupported_roots();
        assert!(roots.iter().any(|r| mount.starts_with(r)), "{roots:?}");
    }
    std::fs::remove_dir_all(&index_dir).unwrap();
    drop(_detach);
    let _ = std::fs::remove_file(&image);
    let _ = std::fs::remove_dir(&mount);
}
