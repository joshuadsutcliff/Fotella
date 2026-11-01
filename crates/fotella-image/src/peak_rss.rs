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
    // Uses windows-sys declarations instead of a hand-declared layout and its
    // own psapi extern block. Type-checked against x86_64-pc-windows-msvc only;
    // never run on Windows. Failure or an empty peak is Err, never a zero.
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    // SAFETY: PROCESS_MEMORY_COUNTERS is plain integers, so all-zero is valid.
    let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
    counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: GetCurrentProcess returns a pseudo-handle for this process that
    // needs no closing; `counters` is a live, writable struct whose `cb` states
    // its size.
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) };
    if ok == 0 {
        return Err(format!(
            "K32GetProcessMemoryInfo: {}",
            std::io::Error::last_os_error()
        ));
    }
    u64::try_from(counters.PeakWorkingSetSize)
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
