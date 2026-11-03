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

        let from = CString::new(from.as_os_str().as_bytes())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        let to = CString::new(to.as_os_str().as_bytes())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        before_move()?;
        #[cfg(target_os = "macos")]
        let result = unsafe { renamex_np(from.as_ptr(), to.as_ptr(), 0x0000_0004) };
        #[cfg(target_os = "linux")]
        let result = unsafe { renameat2(-100, from.as_ptr(), -100, to.as_ptr(), 0x0000_0001) };
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let result = {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "exclusive rename is unsupported on this Unix target",
            ));
        };
        if result == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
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
}
