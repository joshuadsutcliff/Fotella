//! Child-owned peak resident measurement shared by the diagnostic harnesses.

#[cfg(target_os = "macos")]
pub fn peak_rss_bytes() -> Result<u64, String> {
    // Darwin's sys/resource.h defines rusage as two timevals and 14 longs.
    #[repr(C)]
    struct Timeval {
        seconds: std::ffi::c_long,
        microseconds: i32,
    }
    #[repr(C)]
    struct Rusage {
        user: Timeval,
        system: Timeval,
        fields: [std::ffi::c_long; 14],
    }
    extern "C" {
        fn getrusage(who: i32, usage: *mut Rusage) -> i32;
    }
    // SAFETY: all-zero integer fields are valid, and getrusage writes the
    // exact Darwin rusage layout into this live buffer. RUSAGE_SELF is zero.
    let mut usage: Rusage = unsafe { std::mem::zeroed() };
    if unsafe { getrusage(0, &mut usage) } != 0 {
        return Err(format!("getrusage: {}", std::io::Error::last_os_error()));
    }
    u64::try_from(usage.fields[0])
        .ok()
        .filter(|&rss| rss > 0)
        .ok_or_else(|| "getrusage returned an empty peak RSS".into())
}

#[cfg(target_os = "linux")]
pub fn peak_rss_bytes() -> Result<u64, String> {
    let status = std::fs::read_to_string("/proc/self/status")
        .map_err(|e| format!("reading /proc/self/status: {e}"))?;
    parse_linux_peak(&status)
}

#[cfg(any(target_os = "linux", test))]
fn parse_linux_peak(status: &str) -> Result<u64, String> {
    let kib = status.lines().find_map(|line| {
        let mut fields = line.strip_prefix("VmHWM:")?.split_whitespace();
        let value = fields.next()?.parse::<u64>().ok()?;
        (fields.next()? == "kB" && fields.next().is_none()).then_some(value)
    });
    kib.and_then(|value| value.checked_mul(1024))
        .filter(|&rss| rss > 0)
        .ok_or_else(|| "missing or invalid VmHWM in /proc/self/status".into())
}

#[cfg(windows)]
pub fn peak_rss_bytes() -> Result<u64, String> {
    #[repr(C)]
    struct Counters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> *mut std::ffi::c_void;
    }
    #[link(name = "psapi")]
    extern "system" {
        fn GetProcessMemoryInfo(
            process: *mut std::ffi::c_void,
            counters: *mut Counters,
            size: u32,
        ) -> i32;
    }
    // SAFETY: all-zero integer fields are valid and the pseudo-handle denotes
    // this process; counters is a writable buffer of exactly cb bytes.
    let mut counters: Counters = unsafe { std::mem::zeroed() };
    counters.cb = std::mem::size_of::<Counters>() as u32;
    if unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            &mut counters,
            std::mem::size_of::<Counters>() as u32,
        )
    } == 0
    {
        return Err(format!(
            "GetProcessMemoryInfo: {}",
            std::io::Error::last_os_error()
        ));
    }
    u64::try_from(counters.peak_working_set_size)
        .ok()
        .filter(|&rss| rss > 0)
        .ok_or_else(|| "Windows returned an empty peak working set".into())
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub fn peak_rss_bytes() -> Result<u64, String> {
    Err("peak RSS is unsupported on this platform".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn linux_high_water_is_required_and_converted() {
        assert_eq!(
            parse_linux_peak("Name:\ttest\nVmHWM:\t123 kB\n").unwrap(),
            125_952
        );
        for invalid in [
            "",
            "VmHWM: 0 kB",
            "VmHWM: 2 MB",
            "VmHWM: 18446744073709551615 kB",
        ] {
            assert!(parse_linux_peak(invalid).is_err());
        }
    }
    #[test]
    fn own_peak_is_present_and_monotonic() {
        let before = peak_rss_bytes().unwrap();
        let mut bytes = vec![0_u8; 4 * 1024 * 1024];
        for byte in bytes.iter_mut().step_by(4096) {
            *byte = 1;
        }
        std::hint::black_box(&bytes);
        assert!(peak_rss_bytes().unwrap() >= before);
    }
}
