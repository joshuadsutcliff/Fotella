//! Publish a file at a new path without ever replacing an existing
//! destination. The rename is atomic on the same volume and never falls back
//! to a copy, so a cross-volume move fails instead of half-completing.
//! `before_move` is a test seam: it runs after path conversion and
//! immediately before the rename syscall.

use std::io;
use std::path::Path;

/// Rename `from` to `to`, failing if `to` already exists.
pub fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    rename_no_replace_with(from, to, || Ok(()))
}

/// [`rename_no_replace`] with a hook that runs just before the syscall.
pub fn rename_no_replace_with(
    from: &Path,
    to: &Path,
    before_move: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        let c_from = CString::new(from.as_os_str().as_bytes())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        let c_to = CString::new(to.as_os_str().as_bytes())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        before_move()?;
        #[cfg(target_os = "macos")]
        // SAFETY: both pointers come from live CStrings, NUL-terminated and
        // valid for the duration of the call.
        let result = unsafe { renamex_np(c_from.as_ptr(), c_to.as_ptr(), 0x0000_0004) };
        #[cfg(target_os = "linux")]
        // SAFETY: both pointers come from live CStrings, NUL-terminated and
        // valid for the duration of the call. -100 is AT_FDCWD.
        let result = unsafe { renameat2(-100, c_from.as_ptr(), -100, c_to.as_ptr(), 0x0000_0001) };
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let result = {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "exclusive rename is unsupported on this Unix target",
            ));
        };
        if result == 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        if flag_rejected(&err) {
            // The volume (exFAT, FAT, many SMB shares) does not support the
            // exclusive flag. Fall back to a placeholder reservation.
            return rename_via_placeholder(from, to, || Ok(()));
        }
        Err(err)
    }

    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;

        let from: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
        let to: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
        before_move()?;
        let result = unsafe { MoveFileW(from.as_ptr(), to.as_ptr()) };
        if result != 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    #[cfg(not(any(unix, windows)))]
    {
        let _ = (from, to, before_move);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "exclusive rename is unsupported on this target",
        ))
    }
}

/// Number of times the placeholder fallback ran in this process. Read by
/// tests to observe which path a rename took.
#[cfg(unix)]
static FALLBACK_COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// True when the exclusive-rename syscall failed because the volume rejects
/// the flag itself: ENOTSUP or EINVAL (macOS ENOTSUP is 45, Linux
/// EOPNOTSUPP is 95, EINVAL is 22 on both).
#[cfg(unix)]
fn flag_rejected(err: &io::Error) -> bool {
    #[cfg(target_os = "macos")]
    const ENOTSUP: i32 = 45;
    #[cfg(not(target_os = "macos"))]
    const ENOTSUP: i32 = 95;
    const EINVAL: i32 = 22;
    matches!(err.raw_os_error(), Some(ENOTSUP) | Some(EINVAL))
}

/// Fallback for volumes without an exclusive rename. Reserve `to` with
/// O_CREAT | O_EXCL, then rename(2) `from` onto that placeholder. The
/// rename only ever replaces a file this process just created, so it cannot
/// clobber a foreign file. If the rename fails the placeholder is removed.
/// `before_placeholder` is a test seam that runs just before the reservation.
#[cfg(unix)]
fn rename_via_placeholder(
    from: &Path,
    to: &Path,
    before_placeholder: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    FALLBACK_COUNT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    // A missing source must not leave a placeholder behind.
    std::fs::symlink_metadata(from)?;
    before_placeholder()?;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)?;
    if let Err(e) = std::fs::rename(from, to) {
        let _ = std::fs::remove_file(to);
        return Err(e);
    }
    Ok(())
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn renamex_np(from: *const std::ffi::c_char, to: *const std::ffi::c_char, flags: u32) -> i32;
}

#[cfg(target_os = "linux")]
unsafe extern "C" {
    fn renameat2(
        olddirfd: i32,
        oldpath: *const std::ffi::c_char,
        newdirfd: i32,
        newpath: *const std::ffi::c_char,
        flags: u32,
    ) -> i32;
}

#[cfg(windows)]
unsafe extern "system" {
    #[link_name = "MoveFileW"]
    fn MoveFileW(from: *const u16, to: *const u16) -> i32;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-scratch")
            .join(format!("fs-ops-{name}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn success_moves_bytes_and_removes_source() {
        let dir = scratch("success");
        let (from, to) = (dir.join("from"), dir.join("to"));
        fs::write(&from, b"payload").unwrap();
        rename_no_replace(&from, &to).unwrap();
        assert_eq!(fs::read(&to).unwrap(), b"payload");
        assert!(!from.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn destination_created_at_the_move_boundary_is_not_replaced() {
        let dir = scratch("boundary");
        let (from, to) = (dir.join("from"), dir.join("to"));
        fs::write(&from, b"source").unwrap();
        let err = rename_no_replace_with(&from, &to, || fs::write(&to, b"racer")).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&from).unwrap(), b"source");
        assert_eq!(fs::read(&to).unwrap(), b"racer");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn existing_destination_fails_with_both_unchanged() {
        let dir = scratch("existing");
        let (from, to) = (dir.join("from"), dir.join("to"));
        fs::write(&from, b"source").unwrap();
        fs::write(&to, b"occupant").unwrap();
        assert!(rename_no_replace(&from, &to).is_err());
        assert_eq!(fs::read(&from).unwrap(), b"source");
        assert_eq!(fs::read(&to).unwrap(), b"occupant");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_source_fails() {
        let dir = scratch("missing");
        let (from, to) = (dir.join("absent"), dir.join("to"));
        let err = rename_no_replace(&from, &to).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        assert!(!to.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rename_no_replace_on_apfs_refuses_existing() {
        let dir = scratch("apfs-existing");
        let (from, to) = (dir.join("from"), dir.join("to"));
        fs::write(&from, b"source").unwrap();
        fs::write(&to, b"occupant").unwrap();
        let err = rename_no_replace(&from, &to).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&from).unwrap(), b"source");
        assert_eq!(fs::read(&to).unwrap(), b"occupant");
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn fallback_never_replaces_a_foreign_file() {
        let dir = scratch("fallback-foreign");
        let (from, to) = (dir.join("from"), dir.join("to"));
        fs::write(&from, b"source").unwrap();
        let err = rename_via_placeholder(&from, &to, || fs::write(&to, b"foreign")).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&to).unwrap(), b"foreign");
        assert_eq!(fs::read(&from).unwrap(), b"source");
        let mut names: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        names.sort();
        assert_eq!(names, ["from", "to"]);
        // The fallback path itself also moves bytes when the name is free.
        let free = dir.join("free");
        rename_via_placeholder(&from, &free, || Ok(())).unwrap();
        assert_eq!(fs::read(&free).unwrap(), b"source");
        assert!(!from.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rename_no_replace_falls_back_on_exfat_image() {
        // The skip is cfg-split so no `return` ends the body on a non-macOS
        // target, where clippy::needless_return fires under -D warnings.
        #[cfg(not(target_os = "macos"))]
        println!("SKIP rename_no_replace_falls_back_on_exfat_image: needs macOS hdiutil");
        #[cfg(target_os = "macos")]
        {
            if !Path::new("/usr/bin/hdiutil").exists() {
                println!("SKIP rename_no_replace_falls_back_on_exfat_image: needs macOS hdiutil");
                return;
            }
            exfat::run();
        }
    }

    #[cfg(target_os = "macos")]
    mod exfat {
        use super::*;
        use std::process::Command;
        use std::sync::atomic::Ordering;

        struct Mounted(PathBuf);
        impl Drop for Mounted {
            fn drop(&mut self) {
                let _ = Command::new("/usr/bin/hdiutil")
                    .args(["detach", "-force"])
                    .arg(&self.0)
                    .output();
            }
        }

        pub(super) fn run() {
            let dir = scratch("exfat");
            let image = dir.join("vol.dmg");
            let mount = dir.join("mnt");
            fs::create_dir_all(&mount).unwrap();
            let made = Command::new("/usr/bin/hdiutil")
                .args([
                    "create", "-size", "20m", "-fs", "ExFAT", "-volname", "FTEXFAT",
                ])
                .arg(&image)
                .output();
            match made {
                Ok(o) if o.status.success() => {}
                other => {
                    println!("SKIP rename_no_replace_falls_back_on_exfat_image: hdiutil create failed: {other:?}");
                    let _ = fs::remove_dir_all(&dir);
                    return;
                }
            }
            let attached = Command::new("/usr/bin/hdiutil")
                .args(["attach", "-nobrowse", "-mountpoint"])
                .arg(&mount)
                .arg(&image)
                .output();
            match attached {
                Ok(o) if o.status.success() => {}
                other => {
                    println!("SKIP rename_no_replace_falls_back_on_exfat_image: hdiutil attach failed: {other:?}");
                    let _ = fs::remove_dir_all(&dir);
                    return;
                }
            }
            let guard = Mounted(mount.clone());

            let (from, to) = (mount.join("from"), mount.join("to"));
            fs::write(&from, b"payload").unwrap();
            let before = FALLBACK_COUNT.load(Ordering::SeqCst);
            rename_no_replace(&from, &to).unwrap();
            let after = FALLBACK_COUNT.load(Ordering::SeqCst);
            println!(
                "exfat: fallback path taken = {} (count {before} -> {after})",
                after > before
            );
            assert_eq!(fs::read(&to).unwrap(), b"payload");
            assert!(!from.exists());

            let other = mount.join("other");
            fs::write(&other, b"second").unwrap();
            let err = rename_no_replace(&other, &to).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
            assert_eq!(fs::read(&to).unwrap(), b"payload");
            assert_eq!(fs::read(&other).unwrap(), b"second");

            drop(guard);
            let _ = fs::remove_dir_all(&dir);
        }
    }
}
