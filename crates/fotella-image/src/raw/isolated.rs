//! Parent side of the RAW worker: spawn, supervise, read the frame back.
//!
//! The worker is a separate executable so a rawler panic, abort or runaway
//! allocation can only kill that process. The parent bounds it three ways: a
//! preflight file size check, a wall-clock timeout and a resident-memory
//! ceiling sampled while it runs. Every exit path kills and reaps the child
//! and removes the temp frame file.

use std::ffi::OsString;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::wire::read_frame;
use super::{RawDecodeError, RawDecoder, RawFrame};

/// Resource limits for one worker run.
///
/// These are provisional until the increment 7 governor measures real
/// multipliers. For scale, the 2026-10-20 spike measured a 166 MB peak for a
/// 12 MP DNG.
#[derive(Clone, Debug)]
pub struct WorkerLimits {
    /// Wall-clock limit before the worker is killed.
    pub timeout: Duration,
    /// Resident memory ceiling in bytes.
    pub rss_ceiling_bytes: u64,
    /// Largest source file accepted by the preflight.
    pub max_file_bytes: u64,
    /// Largest sample count the frame reader will accept.
    pub max_samples: u64,
}

impl Default for WorkerLimits {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(30),
            rss_ceiling_bytes: 1 << 30,
            max_file_bytes: 512 << 20,
            max_samples: 400_000_000,
        }
    }
}

/// Measurements from one supervised worker run.
#[derive(Clone, Debug)]
pub struct WorkerReport {
    /// Wall time from spawn to frame read.
    pub elapsed: Duration,
    /// Highest sampled resident size, or `None` where sampling is unsupported.
    pub peak_rss_bytes: Option<u64>,
}

/// A [`RawDecoder`] that runs the engine in a supervised child process.
///
/// The worker path is an explicit argument; the app is not the worker.
#[derive(Clone, Debug)]
pub struct IsolatedRawDecoder {
    worker: PathBuf,
    limits: WorkerLimits,
}

/// Removes the temp frame file on every path out of a run.
struct TempGuard(PathBuf);

impl Drop for TempGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_frame_path() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "fotella-raw-{}-{nanos}-{n}.frame",
        std::process::id()
    ))
}

impl IsolatedRawDecoder {
    /// Build a decoder that launches `worker_exe` under `limits`.
    pub fn new(worker_exe: impl Into<PathBuf>, limits: WorkerLimits) -> Self {
        Self {
            worker: worker_exe.into(),
            limits,
        }
    }

    /// Decode and also report elapsed time and peak resident memory.
    pub fn decode_with_report(
        &self,
        path: &Path,
    ) -> Result<(RawFrame, WorkerReport), RawDecodeError> {
        let bytes = std::fs::metadata(path)
            .map_err(|source| RawDecodeError::Io {
                path: path.to_path_buf(),
                source,
            })?
            .len();
        if bytes > self.limits.max_file_bytes {
            return Err(RawDecodeError::TooLarge {
                path: path.to_path_buf(),
                bytes,
                limit: self.limits.max_file_bytes,
            });
        }
        let max_samples = self.limits.max_samples;
        self.supervise(path, false, |out| {
            vec![
                "decode".into(),
                path.as_os_str().to_owned(),
                out.as_os_str().to_owned(),
                max_samples.to_string().into(),
            ]
        })
    }

    /// Run a containment probe in the real worker under the same supervision
    /// loop. Test support only; the worker refuses probes without the env var,
    /// which this sets.
    #[doc(hidden)]
    pub fn run_probe(&self, args: &[&str]) -> Result<(RawFrame, WorkerReport), RawDecodeError> {
        let mut full: Vec<OsString> = vec!["probe".into()];
        full.extend(args.iter().map(OsString::from));
        self.supervise(Path::new("<probe>"), true, |_| full)
    }

    fn supervise(
        &self,
        src: &Path,
        probes: bool,
        args: impl FnOnce(&Path) -> Vec<OsString>,
    ) -> Result<(RawFrame, WorkerReport), RawDecodeError> {
        let out = TempGuard(temp_frame_path());
        let mut cmd = Command::new(&self.worker);
        cmd.args(args(&out.0))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        if probes {
            cmd.env("FOTELLA_RAW_WORKER_PROBES", "1");
        }
        let started = Instant::now();
        let mut child = cmd.spawn().map_err(|source| RawDecodeError::Spawn {
            worker: self.worker.clone(),
            source,
        })?;

        // Drain stderr on a thread so a chatty worker cannot block on a full
        // pipe; only the first 4 KiB is kept.
        let mut stderr = child.stderr.take();
        let drain = std::thread::spawn(move || {
            let mut kept = Vec::new();
            if let Some(s) = stderr.as_mut() {
                let mut buf = [0u8; 1024];
                while let Ok(n) = s.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    let room = 4096usize.saturating_sub(kept.len());
                    kept.extend_from_slice(&buf[..n.min(room)]);
                }
            }
            String::from_utf8_lossy(&kept).trim().to_string()
        });
        let stderr_text = |drain: std::thread::JoinHandle<String>| drain.join().unwrap_or_default();

        let pid = child.id();
        let mut peak: Option<u64> = None;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {}
                Err(source) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(RawDecodeError::Io {
                        path: src.to_path_buf(),
                        source,
                    });
                }
            }
            if let Some(rss) = resident_bytes(pid) {
                peak = Some(peak.map_or(rss, |p| p.max(rss)));
                if rss > self.limits.rss_ceiling_bytes {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(RawDecodeError::MemoryCeiling {
                        path: src.to_path_buf(),
                        peak_bytes: rss,
                        limit_bytes: self.limits.rss_ceiling_bytes,
                    });
                }
            }
            if started.elapsed() > self.limits.timeout {
                let _ = child.kill();
                let _ = child.wait();
                return Err(RawDecodeError::Timeout {
                    path: src.to_path_buf(),
                    limit_ms: self.limits.timeout.as_millis() as u64,
                });
            }
            std::thread::sleep(Duration::from_millis(1));
        };

        let text = stderr_text(drain);
        match status.code() {
            Some(0) => {
                let protocol = |message: String| RawDecodeError::Protocol {
                    path: src.to_path_buf(),
                    message,
                };
                let file = std::fs::File::open(&out.0).map_err(|e| protocol(e.to_string()))?;
                let frame = read_frame(&mut BufReader::new(file), self.limits.max_samples)
                    .map_err(protocol)?;
                frame.validate()?;
                Ok((
                    frame,
                    WorkerReport {
                        elapsed: started.elapsed(),
                        peak_rss_bytes: peak,
                    },
                ))
            }
            Some(2) => Err(RawDecodeError::Decode {
                path: src.to_path_buf(),
                message: text,
            }),
            _ => Err(RawDecodeError::WorkerCrashed {
                path: src.to_path_buf(),
                status: describe(&status),
            }),
        }
    }
}

fn describe(status: &std::process::ExitStatus) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return format!("killed by signal {sig}");
        }
    }
    status.to_string()
}

impl RawDecoder for IsolatedRawDecoder {
    fn name(&self) -> &'static str {
        "rawler-isolated"
    }

    fn decode(&self, path: &Path) -> Result<RawFrame, RawDecodeError> {
        self.decode_with_report(path).map(|(frame, _)| frame)
    }
}

// Why there is no `setrlimit(RLIMIT_AS)` in the worker: the 2026-10-20 spike
// measured macOS refusing RLIMIT_AS with EINVAL at 128 MiB and 192 MiB, and an
// address-space limit counts reserved virtual memory rather than resident
// pages anyway. So the parent samples resident memory and kills the worker.
// The spike measured enforcement overshooting by about 1.9 MB because it acts
// after a sample; that overshoot is the documented cost.
//
// No crate lint forbids `unsafe`; the FFI calls below carry SAFETY comments.

/// Resident memory of `pid` in bytes, or `None` if it cannot be read.
///
/// Implemented for macOS (`proc_pidinfo`) and Linux (`/proc/<pid>/statm`). On
/// other targets this returns `None`, so the memory ceiling is not enforced and
/// only the timeout and the preflight apply. Windows needs a Job Object memory
/// limit, which is left to a later increment.
#[cfg(target_os = "macos")]
fn resident_bytes(pid: u32) -> Option<u64> {
    // Mirrors `struct proc_taskinfo` from <sys/proc_info.h>.
    #[repr(C)]
    #[derive(Default)]
    struct ProcTaskInfo {
        virtual_size: u64,
        resident_size: u64,
        total_user: u64,
        total_system: u64,
        threads_user: u64,
        threads_system: u64,
        policy: i32,
        faults: i32,
        pageins: i32,
        cow_faults: i32,
        messages_sent: i32,
        messages_received: i32,
        syscalls_mach: i32,
        syscalls_unix: i32,
        context_switches: i32,
        thread_count: i32,
        running_count: i32,
        priority: i32,
    }

    #[link(name = "proc")]
    extern "C" {
        fn proc_pidinfo(
            pid: i32,
            flavor: i32,
            arg: u64,
            buffer: *mut ProcTaskInfo,
            size: i32,
        ) -> i32;
    }

    // Flavor 4 is PROC_PIDTASKINFO.
    let mut info = ProcTaskInfo::default();
    let expected = std::mem::size_of::<ProcTaskInfo>() as i32;
    // SAFETY: `info` is a live, correctly sized `repr(C)` buffer and `expected`
    // is its exact size, so proc_pidinfo cannot write out of bounds; it reports
    // failure through its return value, which is checked below.
    let read = unsafe { proc_pidinfo(pid as i32, 4, 0, &mut info, expected) };
    (read == expected).then_some(info.resident_size)
}

#[cfg(target_os = "linux")]
fn resident_bytes(pid: u32) -> Option<u64> {
    extern "C" {
        fn sysconf(name: std::ffi::c_int) -> std::ffi::c_long;
    }
    // _SC_PAGESIZE is 30 on Linux. Asking the OS beats assuming 4096, which is
    // wrong on some arm64 and ppc64 kernels; sysconf is already in libc, so
    // this adds no dependency.
    // SAFETY: sysconf takes an integer and has no memory-safety preconditions.
    let page = unsafe { sysconf(30) };
    let page = if page > 0 { page as u64 } else { 4096 };
    let statm = std::fs::read_to_string(format!("/proc/{pid}/statm")).ok()?;
    // statm fields: size resident shared ...; field 2 is resident pages.
    let resident: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
    resident.checked_mul(page)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn resident_bytes(_pid: u32) -> Option<u64> {
    None
}
