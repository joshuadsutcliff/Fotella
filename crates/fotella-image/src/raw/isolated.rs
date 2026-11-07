//! Parent side of the RAW worker: spawn, supervise, read the frame back.
//!
//! The worker is a separate executable so a rawler panic, abort or runaway
//! allocation can only kill that process. The parent bounds it three ways: a
//! preflight file size check, a wall-clock timeout and a resident-memory
//! ceiling sampled while it runs. Every exit path kills and reaps the child
//! and removes the temp frame file.

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::wire::read_frame;
use fotella_core::{MemoryGovernor, MemoryKind, MemoryLease};

use super::{
    decode_reservation, decoder_hint, probe_reservation, DecoderIdentity, RawDecodeError, RawFrame,
    RawProbeRecord, ReservationEvidence, SAMPLER_OVERSHOOT_BYTES,
};

/// Resource limits for one worker run.
///
/// Memory is absent here by design. Production admission comes only from the
/// shared [`MemoryGovernor`] and the measured decoder reservation.
#[derive(Clone, Debug)]
pub struct WorkerLimits {
    /// Wall-clock limit before the worker is killed.
    pub timeout: Duration,
    /// Largest source file accepted by the preflight.
    pub max_file_bytes: u64,
    /// Largest sample count the frame reader will accept.
    pub max_samples: u64,
}

impl Default for WorkerLimits {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(30),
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
    /// Decoder-specific probe reservation selected from the source header.
    pub probe_reservation_bytes: u64,
    /// Reservation selected from the worker's checked probe record.
    pub decode_reservation_bytes: u64,
    /// Maximum held by the in-place probe-to-decode lease upgrade.
    pub authorized_bytes: u64,
    /// Sampled bytes above the reservation but within the hard ceiling.
    pub sampler_overrun_bytes: u64,
    /// Decoder identity returned by the worker, not inferred from frame shape.
    pub decoder_identity: Option<DecoderIdentity>,
    /// Measurement status attached to the selected decode formula.
    pub reservation_evidence: Option<ReservationEvidence>,
    /// The process-wide number of the managed decode that produced this
    /// report, from [`last_decode_run`]'s counter; `None` for a probe. A
    /// route that shows it names the one worker run its pixels came from.
    pub decode_run: Option<u64>,
}

/// The last managed decode run [`IsolatedRawDecoder::decode_leased_with_report`]
/// started in this process.
static LAST_DECODE_RUN: AtomicU64 = AtomicU64::new(0);

/// The number of the most recent managed RAW decode started in this process,
/// or 0 before the first. Every call to
/// [`IsolatedRawDecoder::decode_leased_with_report`] (and so every
/// [`IsolatedRawDecoder::decode_source`]) takes the next integer before it
/// reads the file, so a caller can bracket a job and count the worker runs.
pub fn last_decode_run() -> u64 {
    LAST_DECODE_RUN.load(Ordering::SeqCst)
}

/// A [`RawDecoder`] that runs the engine in a supervised child process.
///
/// The worker path is an explicit argument; the app is not the worker.
#[derive(Clone, Debug)]
pub struct IsolatedRawDecoder {
    worker: PathBuf,
    limits: WorkerLimits,
    governor: MemoryGovernor,
}

/// A decoded frame whose exact pixel payload stays charged to the governor.
pub struct LeasedRawFrame {
    frame: RawFrame,
    _lease: MemoryLease,
}

impl Deref for LeasedRawFrame {
    type Target = RawFrame;

    fn deref(&self) -> &Self::Target {
        &self.frame
    }
}

impl std::fmt::Debug for LeasedRawFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LeasedRawFrame")
            .field("width", &self.frame.width)
            .field("height", &self.frame.height)
            .field("leased_bytes", &self._lease.bytes())
            .finish()
    }
}

impl LeasedRawFrame {
    /// Bytes the frame's lease holds.
    pub fn leased_bytes(&self) -> u64 {
        self._lease.bytes()
    }

    /// Diagnostic only: release the pixel lease and return the frame, whose
    /// pixels then sit outside the governor. Tests and oracles use it; no
    /// production path may, because the frame stays allocated after its bytes
    /// have been returned.
    pub fn into_unleased_diagnostic(self) -> RawFrame {
        let Self { frame, _lease } = self;
        frame
    }

    /// A frame and the lease that covers it, for in-crate tests that need a
    /// leased frame without launching the worker.
    #[cfg(test)]
    pub(crate) fn from_parts_for_test(frame: RawFrame, lease: MemoryLease) -> Self {
        Self {
            frame,
            _lease: lease,
        }
    }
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
    /// Build a decoder that launches `worker_exe` under `limits` and admits
    /// every decode against the application's one memory governor. There is
    /// no constructor that makes a governor of its own.
    pub fn with_governor(
        worker_exe: impl Into<PathBuf>,
        limits: WorkerLimits,
        governor: MemoryGovernor,
    ) -> Self {
        Self {
            worker: worker_exe.into(),
            limits,
            governor,
        }
    }

    /// The shared governor used by this decoder, exposed for job accounting
    /// and diagnostics.
    pub fn memory_governor(&self) -> MemoryGovernor {
        self.governor.clone()
    }

    /// The largest resident-set ceiling this supervisor enforces on a managed
    /// decode: the decode lease (at most the governor's whole budget, since
    /// admission refuses more) plus [`SAMPLER_OVERSHOOT_BYTES`], the same sum
    /// `supervise_managed` computes as `hard_ceiling` for a real lease.
    /// [claude-code 2026-10-31]
    pub fn max_hard_ceiling_bytes(&self) -> u64 {
        self.governor
            .budget_bytes()
            .saturating_add(SAMPLER_OVERSHOOT_BYTES)
    }

    /// The worker-RSS capability as this supervisor sees it: the ceiling is
    /// [`Self::max_hard_ceiling_bytes`], and the measurement comes from the
    /// supervisor's own `resident_bytes` reader through [`worker_rss_report`],
    /// not a second reader. No worker runs until a decode is asked for, so
    /// the reader is exercised on this (the supervising) process: an
    /// Available report proves the reader the ceiling depends on works here,
    /// and its `measured_bytes` is this process's resident set, not a
    /// worker's. Where there is no reader the report is `Unsupported` and the
    /// ceiling is not enforced. [claude-code 2026-10-31]
    pub fn rss_capability(
        &self,
    ) -> fotella_core::platform_capability::CapabilityReport<
        fotella_core::platform_capability::RssCeiling,
    > {
        worker_rss_report(std::process::id(), self.max_hard_ceiling_bytes())
    }

    /// The engine name recorded in develop recipes.
    pub fn name(&self) -> &'static str {
        "rawler-isolated"
    }

    /// Diagnostic only: decode, report, and return the frame outside the
    /// governor (see [`LeasedRawFrame::into_unleased_diagnostic`]).
    pub fn decode_unleased_diagnostic(
        &self,
        path: &Path,
    ) -> Result<(RawFrame, WorkerReport), RawDecodeError> {
        self.decode_leased_with_report(path)
            .map(|(frame, report)| (frame.into_unleased_diagnostic(), report))
    }

    /// Decode `path` and return it behind the still decoder contract:
    /// [`crate::DecodedSource::from_raw`] over the leased frame, with the
    /// orientation, white balance and matrix assumptions as diagnostics. This
    /// is the RAW entry point that returns the shared result; the frame and
    /// its lease are kept as the worker returned them.
    pub fn decode_source(
        &self,
        path: &Path,
    ) -> Result<(crate::DecodedSource, WorkerReport), RawDecodeError> {
        self.decode_leased_with_report(path)
            .map(|(frame, report)| (crate::DecodedSource::from_raw(frame), report))
    }

    /// Decode while keeping the returned pixel payload leased until drop. The
    /// decode holds the governor's job lock shared, so a job whose plan
    /// serializes decode and render does not overlap it.
    pub fn decode_leased_with_report(
        &self,
        path: &Path,
    ) -> Result<(LeasedRawFrame, WorkerReport), RawDecodeError> {
        let run = LAST_DECODE_RUN.fetch_add(1, Ordering::SeqCst) + 1;
        let _job = self.governor.shared_job();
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
        self.supervise_managed(path, bytes)
            .map(|(frame, mut report)| {
                report.decode_run = Some(run);
                (frame, report)
            })
    }

    fn supervise_managed(
        &self,
        path: &Path,
        source_bytes: u64,
    ) -> Result<(LeasedRawFrame, WorkerReport), RawDecodeError> {
        let hint = decoder_hint(path);
        let probe_bytes =
            probe_reservation(hint, source_bytes).map_err(|error| RawDecodeError::Admission {
                path: path.to_path_buf(),
                message: error.to_string(),
            })?;
        let mut lease = self
            .governor
            .try_acquire(MemoryKind::Decode, probe_bytes)
            .map_err(|error| RawDecodeError::Admission {
                path: path.to_path_buf(),
                message: error.to_string(),
            })?;
        let mut hard_ceiling = lease
            .bytes()
            .checked_add(SAMPLER_OVERSHOOT_BYTES)
            .ok_or_else(|| RawDecodeError::Admission {
                path: path.to_path_buf(),
                message: "worker ceiling arithmetic overflowed".into(),
            })?;

        let out = TempGuard(temp_frame_path());
        let mut command = Command::new(&self.worker);
        command
            .args([
                OsString::from("decode-managed"),
                path.as_os_str().to_owned(),
                out.0.as_os_str().to_owned(),
                self.limits.max_samples.to_string().into(),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // No console window flashes for the worker on Windows.
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let started = Instant::now();
        let mut child = command.spawn().map_err(|source| RawDecodeError::Spawn {
            worker: self.worker.clone(),
            source,
        })?;

        let mut stderr = child.stderr.take();
        let drain = std::thread::spawn(move || {
            let mut kept = Vec::new();
            if let Some(stream) = stderr.as_mut() {
                let mut buffer = [0u8; 1024];
                while let Ok(read) = stream.read(&mut buffer) {
                    if read == 0 {
                        break;
                    }
                    let room = 4096usize.saturating_sub(kept.len());
                    kept.extend_from_slice(&buffer[..read.min(room)]);
                }
            }
            String::from_utf8_lossy(&kept).trim().to_string()
        });
        let stderr_text = |drain: std::thread::JoinHandle<String>| {
            drain
                .join()
                .unwrap_or_else(|_| "worker stderr reader panicked".into())
        };

        let stdout = child.stdout.take().expect("managed worker stdout is piped");
        let (probe_tx, probe_rx) = mpsc::sync_channel(1);
        let probe_reader = std::thread::spawn(move || {
            let mut line = Vec::new();
            let read = BufReader::new(stdout)
                .take(4097)
                .read_until(b'\n', &mut line);
            let result = match read {
                Ok(_) if line.len() <= 4096 && line.ends_with(b"\n") => {
                    String::from_utf8(line).map_err(|_| "probe record is not UTF-8".to_string())
                }
                Ok(_) if line.len() > 4096 => Err("probe record exceeds 4096 bytes".into()),
                Ok(_) => Err("worker closed stdout before the probe record".into()),
                Err(error) => Err(format!("reading probe record: {error}")),
            };
            let _ = probe_tx.send(result);
        });

        let pid = child.id();
        let mut peak = None;
        let probe_line = loop {
            match probe_rx.try_recv() {
                Ok(Ok(line)) => break line,
                Ok(Err(message)) => {
                    if message == "worker closed stdout before the probe record" {
                        let status = child.wait().map_err(|source| RawDecodeError::Io {
                            path: path.to_path_buf(),
                            source,
                        })?;
                        let _ = probe_reader.join();
                        let text = stderr_text(drain);
                        return match status.code() {
                            Some(2) => Err(RawDecodeError::Decode {
                                path: path.to_path_buf(),
                                message: text,
                            }),
                            _ => Err(RawDecodeError::WorkerCrashed {
                                path: path.to_path_buf(),
                                status: describe(&status),
                            }),
                        };
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = probe_reader.join();
                    let _ = stderr_text(drain);
                    return Err(RawDecodeError::Protocol {
                        path: path.to_path_buf(),
                        message,
                    });
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = probe_reader.join();
                    let _ = stderr_text(drain);
                    return Err(RawDecodeError::Protocol {
                        path: path.to_path_buf(),
                        message: "probe record channel closed".into(),
                    });
                }
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    let _ = probe_reader.join();
                    let text = stderr_text(drain);
                    return match status.code() {
                        Some(2) => Err(RawDecodeError::Decode {
                            path: path.to_path_buf(),
                            message: text,
                        }),
                        _ => Err(RawDecodeError::WorkerCrashed {
                            path: path.to_path_buf(),
                            status: describe(&status),
                        }),
                    };
                }
                Ok(None) => {}
                Err(source) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = probe_reader.join();
                    let _ = stderr_text(drain);
                    return Err(RawDecodeError::Io {
                        path: path.to_path_buf(),
                        source,
                    });
                }
            }
            if let Some(rss) = resident_bytes(pid) {
                peak = Some(peak.map_or(rss, |value: u64| value.max(rss)));
                if rss > hard_ceiling {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = probe_reader.join();
                    let _ = stderr_text(drain);
                    return Err(RawDecodeError::MemoryCeiling {
                        path: path.to_path_buf(),
                        peak_bytes: rss,
                        limit_bytes: hard_ceiling,
                        overrun_bytes: rss.saturating_sub(lease.bytes()),
                    });
                }
            }
            if started.elapsed() > self.limits.timeout {
                let _ = child.kill();
                let _ = child.wait();
                let _ = probe_reader.join();
                let _ = stderr_text(drain);
                return Err(RawDecodeError::Timeout {
                    path: path.to_path_buf(),
                    limit_ms: self.limits.timeout.as_millis() as u64,
                });
            }
            std::thread::sleep(Duration::from_millis(1));
        };
        let _ = probe_reader.join();

        let probe = RawProbeRecord::parse_wire(&probe_line).map_err(|error| {
            let _ = child.kill();
            let _ = child.wait();
            RawDecodeError::Protocol {
                path: path.to_path_buf(),
                message: error.to_string(),
            }
        })?;
        if probe.source_bytes != source_bytes {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stderr_text(drain);
            return Err(RawDecodeError::Protocol {
                path: path.to_path_buf(),
                message: format!(
                    "source size changed from {source_bytes} to {} bytes",
                    probe.source_bytes
                ),
            });
        }
        if hint != DecoderIdentity::Unknown && hint != probe.decoder_identity {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stderr_text(drain);
            return Err(RawDecodeError::Protocol {
                path: path.to_path_buf(),
                message: format!(
                    "header hint {hint:?} disagrees with worker identity {:?}",
                    probe.decoder_identity
                ),
            });
        }
        if probe.sample_count > self.limits.max_samples {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stderr_text(drain);
            return Err(RawDecodeError::Admission {
                path: path.to_path_buf(),
                message: format!(
                    "probe sample count {} exceeds limit {}",
                    probe.sample_count, self.limits.max_samples
                ),
            });
        }
        let decode = decode_reservation(probe).map_err(|error| {
            let _ = child.kill();
            let _ = child.wait();
            RawDecodeError::Admission {
                path: path.to_path_buf(),
                message: error.to_string(),
            }
        })?;
        if let Err(error) = lease.upgrade_to(decode.bytes) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stderr_text(drain);
            return Err(RawDecodeError::Admission {
                path: path.to_path_buf(),
                message: error.to_string(),
            });
        }
        let authorized_bytes = lease.bytes();
        hard_ceiling = match authorized_bytes.checked_add(SAMPLER_OVERSHOOT_BYTES) {
            Some(value) => value,
            None => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stderr_text(drain);
                return Err(RawDecodeError::Admission {
                    path: path.to_path_buf(),
                    message: "worker ceiling arithmetic overflowed".into(),
                });
            }
        };
        let mut stdin = child.stdin.take().expect("managed worker stdin is piped");
        if let Err(source) = stdin.write_all(b"AUTHORIZE\n") {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stderr_text(drain);
            return Err(RawDecodeError::Io {
                path: path.to_path_buf(),
                source,
            });
        }
        drop(stdin);

        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {}
                Err(source) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stderr_text(drain);
                    return Err(RawDecodeError::Io {
                        path: path.to_path_buf(),
                        source,
                    });
                }
            }
            if let Some(rss) = resident_bytes(pid) {
                peak = Some(peak.map_or(rss, |value| value.max(rss)));
                if rss > hard_ceiling {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stderr_text(drain);
                    return Err(RawDecodeError::MemoryCeiling {
                        path: path.to_path_buf(),
                        peak_bytes: rss,
                        limit_bytes: hard_ceiling,
                        overrun_bytes: rss.saturating_sub(authorized_bytes),
                    });
                }
            }
            if started.elapsed() > self.limits.timeout {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stderr_text(drain);
                return Err(RawDecodeError::Timeout {
                    path: path.to_path_buf(),
                    limit_ms: self.limits.timeout.as_millis() as u64,
                });
            }
            std::thread::sleep(Duration::from_millis(1));
        };

        let text = stderr_text(drain);
        match status.code() {
            Some(0) => {}
            Some(2) => {
                return Err(RawDecodeError::Decode {
                    path: path.to_path_buf(),
                    message: text,
                });
            }
            _ => {
                return Err(RawDecodeError::WorkerCrashed {
                    path: path.to_path_buf(),
                    status: describe(&status),
                });
            }
        }

        let protocol = |message: String| RawDecodeError::Protocol {
            path: path.to_path_buf(),
            message,
        };
        let file = std::fs::File::open(&out.0).map_err(|error| protocol(error.to_string()))?;
        let frame =
            read_frame(&mut BufReader::new(file), self.limits.max_samples).map_err(protocol)?;
        frame.validate()?;
        let payload_bytes = match &frame.pixels {
            super::RawPixels::U16(values) => (values.len() as u64).checked_mul(2),
            super::RawPixels::F32(values) => (values.len() as u64).checked_mul(4),
        }
        .ok_or_else(|| RawDecodeError::Protocol {
            path: path.to_path_buf(),
            message: "decoded payload byte count overflowed".into(),
        })?;
        if payload_bytes != probe.payload_bytes {
            return Err(RawDecodeError::Protocol {
                path: path.to_path_buf(),
                message: format!(
                    "decoded payload is {payload_bytes} bytes, probe authorized {}",
                    probe.payload_bytes
                ),
            });
        }
        lease.shrink_to(payload_bytes);
        Ok((
            LeasedRawFrame {
                frame,
                _lease: lease,
            },
            WorkerReport {
                elapsed: started.elapsed(),
                peak_rss_bytes: peak,
                probe_reservation_bytes: probe_bytes,
                decode_reservation_bytes: decode.bytes,
                authorized_bytes,
                sampler_overrun_bytes: peak.unwrap_or(0).saturating_sub(authorized_bytes),
                decoder_identity: Some(probe.decoder_identity),
                reservation_evidence: Some(decode.evidence),
                decode_run: None,
            },
        ))
    }

    /// Run a containment probe in the real worker under the same supervision
    /// loop. Test support only; the worker refuses probes without the env var,
    /// which this sets.
    #[doc(hidden)]
    pub fn run_probe(&self, args: &[&str]) -> Result<(RawFrame, WorkerReport), RawDecodeError> {
        self.run_probe_with_ceiling(args, self.governor.budget_bytes())
    }

    /// Run a containment probe with a test-only hard ceiling.
    #[doc(hidden)]
    pub fn run_probe_with_ceiling(
        &self,
        args: &[&str],
        ceiling_bytes: u64,
    ) -> Result<(RawFrame, WorkerReport), RawDecodeError> {
        let mut full: Vec<OsString> = vec!["probe".into()];
        full.extend(args.iter().map(OsString::from));
        self.supervise(Path::new("<probe>"), true, ceiling_bytes, |_| full)
    }

    fn supervise(
        &self,
        src: &Path,
        probes: bool,
        ceiling_bytes: u64,
        args: impl FnOnce(&Path) -> Vec<OsString>,
    ) -> Result<(RawFrame, WorkerReport), RawDecodeError> {
        let out = TempGuard(temp_frame_path());
        let mut cmd = Command::new(&self.worker);
        cmd.args(args(&out.0))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        // No console window flashes for the worker on Windows.
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        if probes {
            cmd.env("FOTELLA_RAW_WORKER_PROBES", "1");
            // The intentional panic probe stays out of the user's panic log.
            cmd.env(
                fotella_core::panic_log::PANIC_LOG_ENV,
                std::env::temp_dir().join("fotella-raw-worker-probe-panic.log"),
            );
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
                if rss > ceiling_bytes {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(RawDecodeError::MemoryCeiling {
                        path: src.to_path_buf(),
                        peak_bytes: rss,
                        limit_bytes: ceiling_bytes,
                        overrun_bytes: rss.saturating_sub(ceiling_bytes),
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
                        probe_reservation_bytes: 0,
                        decode_reservation_bytes: 0,
                        authorized_bytes: ceiling_bytes,
                        sampler_overrun_bytes: peak.unwrap_or(0).saturating_sub(ceiling_bytes),
                        decoder_identity: None,
                        reservation_evidence: None,
                        decode_run: None,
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
/// Implemented for macOS (`proc_pidinfo`), Linux (`/proc/<pid>/statm`) and
/// Windows (`OpenProcess` + `K32GetProcessMemoryInfo` working set, no process
/// spawn). The Windows reader is type-checked against `x86_64-pc-windows-msvc`
/// but has never been run on Windows. On other targets this returns `None`, so
/// the memory ceiling is not enforced and only the timeout and the preflight
/// apply. Behaviour references (no code copied): lightcraft
/// `crates/engine/src/memory.rs` tracks cache bytes not RSS and returns `None`
/// on Windows; effectcraft `crates/engine/src/system/sysinfo.rs` memory()
/// prefers GlobalMemoryStatusEx over a PowerShell spawn.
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

/// Windows: the working set is the resident set. `PROCESS_QUERY_LIMITED_INFORMATION`
/// is enough for `K32GetProcessMemoryInfo` on a child this process spawned, and
/// asks for far less than `PROCESS_QUERY_INFORMATION`, so it still works on a
/// worker that dropped privileges. Any failure (no such pid, access denied)
/// is `None`, which the callers already treat as "no sample this tick".
/// [claude-code 2026-10-31]
#[cfg(windows)]
fn resident_bytes(pid: u32) -> Option<u64> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    // SAFETY: OpenProcess takes plain integers; a null handle is the failure
    // value and is checked before use.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return None;
    }
    // SAFETY: PROCESS_MEMORY_COUNTERS is plain integers, so all-zero is valid.
    let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
    counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: `handle` is a live process handle and `counters` is a live,
    // correctly sized struct whose `cb` states its size.
    let ok = unsafe { K32GetProcessMemoryInfo(handle, &mut counters, counters.cb) };
    // SAFETY: `handle` came from OpenProcess above and is closed exactly once.
    unsafe { CloseHandle(handle) };
    (ok != 0).then_some(counters.WorkingSetSize as u64)
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn resident_bytes(_pid: u32) -> Option<u64> {
    None
}

/// Which reader `resident_bytes` is on this OS, for the capability report.
const RSS_SOURCE: &str = if cfg!(target_os = "macos") {
    "proc_pidinfo"
} else if cfg!(target_os = "linux") {
    "proc_statm"
} else if cfg!(windows) {
    "K32GetProcessMemoryInfo"
} else {
    "none"
};

/// The worker-RSS capability for `pid` as a typed report. `ceiling_bytes` is
/// what the caller enforces for that worker: the decode lease's bytes plus
/// [`SAMPLER_OVERSHOOT_BYTES`], exactly the `hard_ceiling` the supervisor
/// computes. This reuses the supervisor's own reader rather than a second
/// one, so the report says what enforcement sees. On an OS with no reader the
/// report is Unsupported (the ceiling is then not enforced), never a silent
/// zero; a reader that fails on a supported OS is Failed.
/// [claude-code 2026-10-31]
pub fn worker_rss_report(
    pid: u32,
    ceiling_bytes: u64,
) -> fotella_core::platform_capability::CapabilityReport<
    fotella_core::platform_capability::RssCeiling,
> {
    let read = move || resident_bytes(pid);
    let has_reader = cfg!(any(target_os = "macos", target_os = "linux", windows));
    let reader: Option<&dyn Fn() -> Option<u64>> = if has_reader { Some(&read) } else { None };
    fotella_core::platform_capability::rss_report(ceiling_bytes, RSS_SOURCE, reader)
}
