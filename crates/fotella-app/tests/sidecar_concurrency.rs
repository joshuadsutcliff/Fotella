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
    SidecarMetadata::new(
        CatalogIndex::open(index_dir.join("index.db")).unwrap(),
        None,
    )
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
                assert_eq!(
                    got.caption.as_deref(),
                    Some(format!("c{}", i - 1).as_str()),
                    "i={i}"
                );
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
    // Close the index first: Windows refuses to delete an open file.
    drop(meta);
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
            assert!(
                close(got, exposure(i)),
                "{}: lost save {i}: {got:?}",
                photo.display()
            );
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
        assert!(
            ca.wait().unwrap().success(),
            "round {round}: child a failed"
        );
        assert!(
            cb.wait().unwrap().success(),
            "round {round}: child b failed"
        );
        let store = edits();
        let want = exposure(CHILD_SAVES);
        assert!(
            close(exposure_on_disk(&store, &a), want),
            "round {round}: a"
        );
        assert!(
            close(exposure_on_disk(&store, &b), want),
            "round {round}: b"
        );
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
    assert!(
        foreign_fresh.exists(),
        "a fresh temp file of another host is kept"
    );
    assert!(
        !foreign_old.exists(),
        "an old temp file of another host is removed"
    );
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
    assert_eq!(
        std::fs::read(&target).unwrap(),
        before,
        "nothing was written"
    );
    let temps = std::fs::read_dir(&dir)
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".tmp")
        })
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
    assert!(
        lock_path.exists(),
        "the lock file persists after a guard drops"
    );
    std::fs::remove_dir_all(&dir).unwrap();
    // Close the index first: Windows refuses to delete an open file.
    drop(meta);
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

/// The fallback, forced through the test seam, on every platform. On a host
/// whose exFAT driver honours the advisory lock (macOS 27), this seam is the
/// only way to drive the fallback at all. The real volume runs in
/// `real_exfat_volume_locks_or_falls_back_with_one_notice`.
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
}

/// The system disk image tool. The full path, so a stray `hdiutil` on PATH
/// is never run.
#[cfg(target_os = "macos")]
const HDIUTIL: &str = "/usr/bin/hdiutil";

/// A blank ExFAT disk image attached under the temp directory. Dropping it
/// detaches the volume and deletes the image, panics included.
#[cfg(target_os = "macos")]
struct ExfatImage {
    base: PathBuf,
    mount: PathBuf,
}

#[cfg(target_os = "macos")]
impl ExfatImage {
    /// Create and attach the image. A failure panics: on macOS this test
    /// proves a real volume, so it never passes by skipping.
    fn attach(name: &str) -> Self {
        let base = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("fotella-wi08-{name}-{}", std::process::id()));
        let mount = base.join("mnt");
        let image = base.join("volume.dmg");
        let _ = Command::new(HDIUTIL)
            .args(["detach", "-force"])
            .arg(&mount)
            .output();
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&mount).unwrap();
        let run = |args: &[&std::ffi::OsStr]| {
            let out = Command::new(HDIUTIL).args(args).output().unwrap();
            assert!(
                out.status.success(),
                "{HDIUTIL} {args:?} exited {}: {}",
                out.status,
                String::from_utf8_lossy(&out.stderr)
            );
        };
        run(&[
            "create".as_ref(),
            "-size".as_ref(),
            "20m".as_ref(),
            "-fs".as_ref(),
            "ExFAT".as_ref(),
            "-volname".as_ref(),
            "FOTWI08".as_ref(),
            image.as_os_str(),
        ]);
        let attached = Self { base, mount };
        run(&[
            "attach".as_ref(),
            "-nobrowse".as_ref(),
            "-mountpoint".as_ref(),
            attached.mount.as_os_str(),
            image.as_os_str(),
        ]);
        attached
    }
}

#[cfg(target_os = "macos")]
impl Drop for ExfatImage {
    fn drop(&mut self) {
        let _ = Command::new(HDIUTIL)
            .args(["detach", "-force"])
            .arg(&self.mount)
            .output();
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

/// Fold (e) of WI-08 on a real ExFAT volume made with `hdiutil`.
///
/// If the volume refuses the advisory lock, the test asserts the natural
/// fallback. If the volume honours it (macOS 27 does), the test asserts that
/// the lock is cross-process and excludes a peer there, and then forces the
/// fallback through the seam on the same real volume. Either way it asserts
/// that the fallback lists the volume root once, which is the source of the
/// library notice, and that a second write through the same path succeeds.
#[cfg(target_os = "macos")]
#[test]
fn real_exfat_volume_locks_or_falls_back_with_one_notice() {
    let volume = ExfatImage::attach("exfat-real");
    let mount = volume.mount.canonicalize().unwrap();
    let mounted = Command::new("/sbin/mount").output().unwrap();
    let mounted = String::from_utf8_lossy(&mounted.stdout);
    let line = mounted
        .lines()
        .find(|l| l.contains(&format!(" on {} (", mount.display())))
        .unwrap_or_else(|| panic!("{} is not mounted:\n{mounted}", mount.display()));
    println!("mount: {line}");
    assert!(line.contains("(exfat"), "the volume is ExFAT: {line}");

    let folder = mount.join("photos");
    std::fs::create_dir_all(&folder).unwrap();
    let target = folder.join(FOTELLA_SIDECAR);
    let index_dir = scratch("exfat-real-index");
    let meta = metadata(&index_dir);
    let store = edits();
    let a = photo(&folder, "a.jpg");
    let b = photo(&folder, "b.jpg");
    let listed = || {
        sidecar::cross_process_unsupported_roots()
            .iter()
            .filter(|r| **r == mount)
            .count()
    };

    // What the file system itself answers to the advisory lock.
    let probe = std::fs::File::create(mount.join("probe.lock")).unwrap();
    let raw = probe.try_lock();
    println!("exFAT File::try_lock returned: {raw:?}");
    let refused = matches!(&raw, Err(std::fs::TryLockError::Error(_)));
    drop(probe);

    // The fallback: a first write, the root listed once, a second write
    // through the same path, the root still listed once, both values read
    // back from the volume.
    let fallback = || {
        meta.write(
            &a,
            &DurableMetadata {
                star: Some(true),
                ..DurableMetadata::default()
            },
        )
        .unwrap();
        let cross = sidecar::try_with_file_lock(&target, |g| g.cross_process()).unwrap();
        assert!(!cross, "the fallback holds the in-process lock only");
        assert_eq!(listed(), 1, "the volume root is listed for the notice");
        store.save(&b, &stack_of(0.5)).unwrap();
        meta.write(
            &a,
            &DurableMetadata {
                star: Some(true),
                caption: Some("second".into()),
                ..DurableMetadata::default()
            },
        )
        .unwrap();
        assert_eq!(listed(), 1, "one notice for the root, not one per write");
    };

    if refused {
        println!("this exFAT driver refuses the advisory lock: natural fallback");
        fallback();
    } else {
        println!("this exFAT driver honours the advisory lock: fallback forced by the seam");
        let cross = sidecar::try_with_file_lock(&target, |g| g.cross_process()).unwrap();
        assert!(cross, "the advisory lock holds on this volume");
        assert_eq!(listed(), 0, "no notice while the lock holds");
        // A peer handle on the lock file excludes the writer on this volume.
        let held = std::fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(folder.join(format!("{FOTELLA_SIDECAR}.lock")))
            .unwrap();
        held.lock().unwrap();
        let busy = sidecar::with_lock_deadline(Duration::from_millis(200), || {
            sidecar::try_with_file_lock(&target, |_| ())
        });
        assert!(
            matches!(busy, Err(SidecarLockError::FolderBusy { .. })),
            "{busy:?}"
        );
        held.unlock().unwrap();
        drop(held);
        sidecar::with_os_lock_unsupported(fallback);
    }

    let read = meta.read(&a).unwrap();
    assert_eq!(read.star, Some(true));
    assert_eq!(read.caption.as_deref(), Some("second"));
    assert!(close(exposure_on_disk(&store, &b), 0.5));
    std::fs::remove_dir_all(&index_dir).unwrap();
    drop(volume);
}
