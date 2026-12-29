//! macOS Screen Recording permission checks and local wall-clock timestamp.

#[cfg(target_os = "macos")]
#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}

/// Whether this process currently has macOS Screen Recording permission.
#[cfg(target_os = "macos")]
pub fn preflight_screen_capture() -> bool {
    // SAFETY: CoreGraphics query taking no arguments.
    unsafe { CGPreflightScreenCaptureAccess() }
}

/// Prompt the OS for macOS Screen Recording permission.
#[cfg(target_os = "macos")]
pub fn request_screen_capture_access() {
    // SAFETY: CoreGraphics request taking no arguments.
    let _ = unsafe { CGRequestScreenCaptureAccess() };
}

/// Whether the current thread is the macOS AppKit main thread.
#[cfg(target_os = "macos")]
pub fn is_main_thread() -> bool {
    objc2::MainThreadMarker::new().is_some()
}

/// Local wall-clock time as `(year, month, day, hour, minute, second)`.
#[cfg(unix)]
pub fn local_time_parts() -> (i32, u32, u32, u32, u32, u32) {
    // SAFETY: `time` accepts null and `localtime_r` fills a plain-data `tm`.
    let tm = unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        tm
    };
    (
        tm.tm_year + 1900,
        (tm.tm_mon + 1) as u32,
        tm.tm_mday as u32,
        tm.tm_hour as u32,
        tm.tm_min as u32,
        tm.tm_sec as u32,
    )
}
