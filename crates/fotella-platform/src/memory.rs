//! OS disk-space query and process working-set trimming.

use std::path::Path;

/// Available free bytes on the filesystem containing `dir`.
pub fn free_disk_bytes(dir: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
        // SAFETY: `path` is NUL-terminated and `stat` is plain writable data.
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::statvfs(path.as_ptr(), &mut stat) };
        if rc != 0 {
            return None;
        }
        #[allow(clippy::unnecessary_cast)]
        (stat.f_bavail as u64).checked_mul(stat.f_frsize as u64)
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let path: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut available: u64 = 0;
        // SAFETY: `path` is NUL-terminated wide text and `available` is writable.
        let ok = unsafe {
            windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
                path.as_ptr(),
                &mut available,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        (ok != 0).then_some(available)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = dir;
        None
    }
}

/// Ask the OS to trim unused pages from this process's working set.
pub fn trim_process_working_set() {
    #[cfg(windows)]
    {
        // SAFETY: `GetCurrentProcess` returns the pseudo-handle for this process.
        unsafe {
            let proc = windows_sys::Win32::System::Threading::GetCurrentProcess();
            let _ = windows_sys::Win32::System::ProcessStatus::K32EmptyWorkingSet(proc);
        }
    }
}
