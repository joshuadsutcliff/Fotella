//! Platform print spooler and directory-writability probes.

#[cfg(all(unix, not(target_os = "macos")))]
use std::path::Path;

/// Check `access(W_OK | X_OK)` on non-macOS Unix without creating a file.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn dir_is_writable(dir: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `path` is NUL-terminated and outlives the call.
    unsafe { libc::access(path.as_ptr(), libc::W_OK | libc::X_OK) == 0 }
}

/// Raw outcome from Windows `EnumPrintersW` and `GetDefaultPrinterW`.
#[cfg(windows)]
pub enum WindowsPrintQuery {
    /// Size query returned ok/err with raw Win32 error code and needed byte count.
    SizeQueryFailed {
        ok: bool,
        last_error: i32,
        needed: u32,
    },
    /// Second enumeration call failed with raw Win32 error code.
    EnumFailed { code: i32 },
    /// Enumeration succeeded.
    Enumerated {
        destinations: Vec<String>,
        default: Option<String>,
    },
}

#[cfg(windows)]
fn wide_to_string(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    // SAFETY: `ptr` points into a live NUL-terminated wide buffer.
    unsafe {
        while *ptr.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
    }
}

#[cfg(windows)]
fn windows_default_printer() -> Option<String> {
    use windows_sys::Win32::Graphics::Printing::GetDefaultPrinterW;
    let mut len: u32 = 0;
    // SAFETY: size query with null buffer writes only `len`.
    unsafe { GetDefaultPrinterW(std::ptr::null_mut(), &mut len) };
    if len == 0 {
        return None;
    }
    let mut buf = vec![0u16; len as usize];
    // SAFETY: `buf` has capacity `len`.
    let ok = unsafe { GetDefaultPrinterW(buf.as_mut_ptr(), &mut len) };
    if ok == 0 {
        return None;
    }
    let name = wide_to_string(buf.as_ptr());
    (!name.is_empty()).then_some(name)
}

/// Enumerate local and connected Windows printers using `EnumPrintersW`.
#[cfg(windows)]
pub fn windows_enumerate_printers() -> WindowsPrintQuery {
    use windows_sys::Win32::Graphics::Printing::{
        EnumPrintersW, PRINTER_ENUM_CONNECTIONS, PRINTER_ENUM_LOCAL, PRINTER_INFO_4W,
    };
    let flags = PRINTER_ENUM_LOCAL | PRINTER_ENUM_CONNECTIONS;
    let mut needed: u32 = 0;
    let mut returned: u32 = 0;
    // SAFETY: size query writes only `needed` and `returned`.
    let ok = unsafe {
        EnumPrintersW(
            flags,
            std::ptr::null(),
            4,
            std::ptr::null_mut(),
            0,
            &mut needed,
            &mut returned,
        )
    } != 0;
    let last_error = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
    // ERROR_INSUFFICIENT_BUFFER = 122
    if !ok && last_error != 122 {
        return WindowsPrintQuery::SizeQueryFailed {
            ok,
            last_error,
            needed,
        };
    }
    if needed == 0 {
        return WindowsPrintQuery::Enumerated {
            destinations: Vec::new(),
            default: None,
        };
    }
    let mut buf = vec![0u64; (needed as usize).div_ceil(8)];
    // SAFETY: `buf` is aligned and at least `needed` bytes long.
    let ok = unsafe {
        EnumPrintersW(
            flags,
            std::ptr::null(),
            4,
            buf.as_mut_ptr().cast::<u8>(),
            needed,
            &mut needed,
            &mut returned,
        )
    } != 0;
    if !ok {
        let code = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
        return WindowsPrintQuery::EnumFailed { code };
    }
    // SAFETY: `buf` starts with `returned` valid `PRINTER_INFO_4W` records.
    let infos = unsafe {
        std::slice::from_raw_parts(buf.as_ptr().cast::<PRINTER_INFO_4W>(), returned as usize)
    };
    let destinations: Vec<String> = infos
        .iter()
        .map(|i| wide_to_string(i.pPrinterName))
        .filter(|n| !n.is_empty())
        .collect();
    WindowsPrintQuery::Enumerated {
        destinations,
        default: windows_default_printer(),
    }
}
