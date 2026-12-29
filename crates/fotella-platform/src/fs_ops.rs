//! OS exclusive rename syscalls (`renamex_np`, `renameat2`, `MoveFileW`).

use std::io;
use std::path::Path;

/// Error returned by [`rename_exclusive_syscall`], distinguishing a pre-syscall
/// failure (invalid path or `before_move` fault) from an OS syscall error.
pub enum ExclusiveRenameError {
    Precheck(io::Error),
    Syscall(io::Error),
}

/// Raw exclusive rename syscall that never replaces an existing destination.
/// Calls `before_move` immediately before the OS syscall.
pub fn rename_exclusive_syscall(
    from: &Path,
    to: &Path,
    before_move: impl FnOnce() -> io::Result<()>,
) -> Result<(), ExclusiveRenameError> {
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        let c_from = CString::new(from.as_os_str().as_bytes()).map_err(|e| {
            ExclusiveRenameError::Precheck(io::Error::new(io::ErrorKind::InvalidInput, e))
        })?;
        let c_to = CString::new(to.as_os_str().as_bytes()).map_err(|e| {
            ExclusiveRenameError::Precheck(io::Error::new(io::ErrorKind::InvalidInput, e))
        })?;
        before_move().map_err(ExclusiveRenameError::Precheck)?;
        #[cfg(target_os = "macos")]
        // SAFETY: both pointers come from live NUL-terminated CStrings.
        let result = unsafe { renamex_np(c_from.as_ptr(), c_to.as_ptr(), 0x0000_0004) };
        #[cfg(target_os = "linux")]
        // SAFETY: both pointers come from live NUL-terminated CStrings; -100 is AT_FDCWD.
        let result = unsafe { renameat2(-100, c_from.as_ptr(), -100, c_to.as_ptr(), 0x0000_0001) };
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let result = {
            return Err(ExclusiveRenameError::Precheck(io::Error::new(
                io::ErrorKind::Unsupported,
                "exclusive rename is unsupported on this Unix target",
            )));
        };
        if result == 0 {
            Ok(())
        } else {
            Err(ExclusiveRenameError::Syscall(io::Error::last_os_error()))
        }
    }

    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;

        let from: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
        let to: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
        before_move().map_err(ExclusiveRenameError::Precheck)?;
        // SAFETY: both wide buffers are NUL-terminated and outlive MoveFileW.
        let result = unsafe { MoveFileW(from.as_ptr(), to.as_ptr()) };
        if result != 0 {
            Ok(())
        } else {
            Err(ExclusiveRenameError::Syscall(io::Error::last_os_error()))
        }
    }

    #[cfg(not(any(unix, windows)))]
    {
        let _ = (from, to, before_move);
        Err(ExclusiveRenameError::Precheck(io::Error::new(
            io::ErrorKind::Unsupported,
            "exclusive rename is unsupported on this target",
        )))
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
