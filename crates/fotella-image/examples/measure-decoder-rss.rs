//! Measure release RAW-worker memory and FTRW readback RSS.
//!
//! Build the worker first, then run this example in release mode:
//!
//! ```text
//! cargo build --release -p fotella-image --features rawler --bin fotella-raw-worker
//! cargo run --release -p fotella-image --features rawler \
//!   --example measure-decoder-rss -- --max-samples 400000000 --runs 3 FILE...
//! ```

use std::ffi::OsString;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fotella_image::raw::wire::read_frame;
use fotella_image::{RawFrame, RawPixels, SampleLayout};

const DEFAULT_RUNS: u32 = 3;
const SAMPLE_INTERVAL: Duration = Duration::from_millis(1);

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempFrame(PathBuf);

impl TempFrame {
    fn new() -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let count = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        Self(std::env::temp_dir().join(format!(
            "fotella-rss-{}-{nanos}-{count}.ftrw",
            std::process::id()
        )))
    }
}

impl Drop for TempFrame {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn usage() -> &'static str {
    "usage: measure-decoder-rss [--probe] [--max-samples N] [--runs N] FILE..."
}

fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if args.first().and_then(|s| s.to_str()) == Some("--single-run") {
        return single_run(&args[1..]);
    }
    if args.first().and_then(|s| s.to_str()) == Some("--single-probe") {
        return single_probe(&args[1..]);
    }

    let mut max_samples = None;
    let mut runs = DEFAULT_RUNS;
    let mut probe = false;
    let mut files = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].to_str() {
            Some("--max-samples") => {
                i += 1;
                max_samples = Some(parse_u64(args.get(i), "--max-samples")?);
            }
            Some("--runs") => {
                i += 1;
                runs = parse_u32(args.get(i), "--runs")?;
                if runs == 0 {
                    return Err("--runs must be greater than zero".into());
                }
            }
            Some("--probe") => probe = true,
            Some(flag) if flag.starts_with('-') => {
                return Err(format!("unknown option {flag}\n{}", usage()));
            }
            _ => files.push(PathBuf::from(&args[i])),
        }
        i += 1;
    }
    let max_samples = if probe {
        max_samples.unwrap_or(0)
    } else {
        max_samples.ok_or_else(|| usage().to_string())?
    };
    if files.is_empty() {
        return Err(usage().into());
    }

    let exe = std::env::current_exe().map_err(|e| format!("finding this executable: {e}"))?;
    let worker = worker_path(&exe)?;
    if !worker.is_file() {
        return Err(format!(
            "worker not found at {}; build it with `cargo build --release -p fotella-image --features rawler --bin fotella-raw-worker`",
            worker.display()
        ));
    }

    let mut json_rows = Vec::new();
    for file in &files {
        for run_number in 1..=runs {
            let output = Command::new(&exe)
                .arg(if probe {
                    "--single-probe"
                } else {
                    "--single-run"
                })
                .arg(&worker)
                .arg(max_samples.to_string())
                .arg(run_number.to_string())
                .arg(file)
                .output()
                .map_err(|e| {
                    format!("starting isolated measurement for {}: {e}", file.display())
                })?;
            eprint!("{}", String::from_utf8_lossy(&output.stderr));
            if !output.status.success() {
                return Err(format!(
                    "measurement failed for {} run {run_number}: {}",
                    file.display(),
                    output.status
                ));
            }
            let row = String::from_utf8(output.stdout)
                .map_err(|_| "measurement child emitted non-UTF-8 JSON".to_string())?;
            json_rows.push(row.trim().to_string());
        }
    }

    println!("JSONL_BEGIN");
    for row in json_rows {
        println!("{row}");
    }
    println!("JSONL_END");
    Ok(())
}

fn single_probe(args: &[OsString]) -> Result<(), String> {
    if args.len() != 4 {
        return Err("internal --single-probe needs WORKER MAX_SAMPLES RUN FILE".into());
    }
    let worker = PathBuf::from(&args[0]);
    let run_number = parse_u32(args.get(2), "RUN")?;
    let source = PathBuf::from(&args[3]);
    let provenance = provenance(&worker)?;
    let source_file_bytes = std::fs::metadata(&source)
        .map_err(|e| format!("stating {}: {e}", source.display()))?
        .len();
    let macos_memory_pressure_level = macos_memory_pressure_level();
    let output = Command::new(&worker)
        .arg("probe")
        .arg("decode-dummy")
        .arg(&source)
        .env("FOTELLA_RAW_WORKER_PROBES", "1")
        .env("FOTELLA_RAW_WORKER_REPORT_RSS", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("spawning {}: {e}", worker.display()))?;
    let worker_stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        return Err(format!(
            "probe failed for {} run {run_number}: {}; stderr: {}",
            source.display(),
            output.status,
            worker_stderr.trim()
        ));
    }
    let kernel = parse_kernel_metrics(&worker_stderr)?;
    let observed_high_water = [
        kernel.maximum_resident_set_size_bytes,
        kernel.peak_memory_footprint_bytes,
    ]
    .into_iter()
    .flatten()
    .max();
    let record =
        String::from_utf8(output.stdout).map_err(|_| "probe emitted non-UTF-8 JSON".to_string())?;
    let record = record.trim();
    if !(record.starts_with('{') && record.ends_with('}')) {
        return Err(format!("probe emitted an invalid record: {record}"));
    }
    println!(
        concat!(
            "{{\"source\":{},\"run\":{},\"source_file_bytes\":{},",
            "\"worker_kernel_max_rss_bytes\":{},",
            "\"worker_peak_memory_footprint_bytes\":{},",
            "\"worker_observed_high_water_bytes\":{},\"probe_record\":{},",
            "\"worker_path\":{},\"worker_path_source\":{},",
            "\"worker_sha256\":{},\"worker_mtime_unix_seconds\":{},",
            "\"repo_head\":{},\"repo_head_commit_unix_seconds\":{},",
            "\"macos_memory_pressure_level\":{}}}"
        ),
        json_string(&source.display().to_string()),
        run_number,
        source_file_bytes,
        json_optional_u64(kernel.maximum_resident_set_size_bytes),
        json_optional_u64(kernel.peak_memory_footprint_bytes),
        json_optional_u64(observed_high_water),
        record,
        json_string(&provenance.worker_path.display().to_string()),
        json_string(provenance.worker_path_source),
        json_string(&provenance.worker_sha256),
        provenance.worker_mtime_unix_seconds,
        json_string(&provenance.repo_head),
        provenance.repo_head_commit_unix_seconds,
        macos_memory_pressure_level.map_or_else(|| "null".into(), |value| value.to_string())
    );
    Ok(())
}

fn parse_u64(value: Option<&OsString>, option: &str) -> Result<u64, String> {
    value
        .and_then(|s| s.to_str())
        .ok_or_else(|| format!("{option} needs an integer"))?
        .parse()
        .map_err(|_| format!("{option} needs an integer"))
}

fn parse_u32(value: Option<&OsString>, option: &str) -> Result<u32, String> {
    let value = parse_u64(value, option)?;
    u32::try_from(value).map_err(|_| format!("{option} exceeds u32"))
}

fn worker_path(exe: &Path) -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("FOTELLA_RAW_WORKER") {
        return Ok(PathBuf::from(path));
    }
    let release = exe
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| format!("cannot derive target/release from {}", exe.display()))?;
    Ok(release.join(format!(
        "fotella-raw-worker{}",
        std::env::consts::EXE_SUFFIX
    )))
}

fn single_run(args: &[OsString]) -> Result<(), String> {
    if args.len() != 4 {
        return Err("internal --single-run needs WORKER MAX_SAMPLES RUN FILE".into());
    }
    let worker = PathBuf::from(&args[0]);
    let max_samples = parse_u64(args.get(1), "MAX_SAMPLES")?;
    let run_number = parse_u32(args.get(2), "RUN")?;
    let source = PathBuf::from(&args[3]);
    let out = TempFrame::new();
    let provenance = provenance(&worker)?;
    let macos_memory_pressure_level = macos_memory_pressure_level();

    let started = Instant::now();
    let output = Command::new(&worker)
        .arg("decode")
        .arg(&source)
        .arg(&out.0)
        .arg(max_samples.to_string())
        .env("FOTELLA_RAW_WORKER_REPORT_RSS", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("spawning {}: {e}", worker.display()))?;
    let worker_wall = started.elapsed();
    let worker_stderr = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        return Err(format!(
            "worker failed for {} run {run_number}: {}; stderr: {}",
            source.display(),
            output.status,
            worker_stderr.trim()
        ));
    }
    let kernel = parse_kernel_metrics(&worker_stderr)?;
    let worker_observed_high_water_bytes = [
        kernel.maximum_resident_set_size_bytes,
        kernel.peak_memory_footprint_bytes,
    ]
    .into_iter()
    .flatten()
    .max();

    let frame_file_bytes = std::fs::metadata(&out.0)
        .map_err(|e| format!("stating {}: {e}", out.0.display()))?
        .len();
    let parent_rss_before_bytes = resident_bytes(std::process::id());
    let stop = Arc::new(AtomicBool::new(false));
    let sampler_stop = Arc::clone(&stop);
    let parent_sampler = std::thread::spawn(move || sample_until(std::process::id(), sampler_stop));
    let parent_read_started = Instant::now();
    let file = File::open(&out.0).map_err(|e| format!("opening {}: {e}", out.0.display()))?;
    let frame = read_frame(&mut BufReader::new(file), max_samples)
        .map_err(|e| format!("reading {}: {e}", out.0.display()))?;
    frame
        .validate()
        .map_err(|e| format!("validating {}: {e}", out.0.display()))?;
    let parent_read_wall = parent_read_started.elapsed();
    let parent_rss_after_bytes = resident_bytes(std::process::id());
    stop.store(true, Ordering::Relaxed);
    let sampled_parent_peak = parent_sampler.join().unwrap_or(None);
    let parent_peak_rss_bytes = [
        parent_rss_before_bytes,
        parent_rss_after_bytes,
        sampled_parent_peak,
    ]
    .into_iter()
    .flatten()
    .max();

    let megapixels = f64::from(frame.width) * f64::from(frame.height) / 1_000_000.0;
    let bytes_per_megapixel = kernel
        .maximum_resident_set_size_bytes
        .map(|rss| rss as f64 / megapixels);
    let observed_bytes_per_megapixel =
        worker_observed_high_water_bytes.map(|peak| peak as f64 / megapixels);
    let (photometric, cfa_name) = match &frame.layout {
        SampleLayout::Cfa(cfa) => ("Cfa", Some(cfa.name.as_str())),
        SampleLayout::LinearRaw => ("LinearRaw", None),
        SampleLayout::BlackIsZero => ("BlackIsZero", None),
    };
    eprintln!(
        "RUN source={} run={} worker_max_rss_bytes={} worker_peak_footprint_bytes={} worker_observed_high_water_bytes={} worker_wall_ms={:.3} parent_peak_rss_bytes={} parent_read_wall_ms={:.3} frame_file_bytes={} geometry={}x{}x{}@{} pixel_kind={} photometric={} cfa={} pressure={}",
        source.display(),
        run_number,
        optional_u64(kernel.maximum_resident_set_size_bytes),
        optional_u64(kernel.peak_memory_footprint_bytes),
        optional_u64(worker_observed_high_water_bytes),
        millis(worker_wall),
        optional_u64(parent_peak_rss_bytes),
        millis(parent_read_wall),
        frame_file_bytes,
        frame.width,
        frame.height,
        frame.channels,
        frame.bits_per_sample,
        pixel_kind(&frame),
        photometric,
        cfa_name.unwrap_or("none"),
        macos_memory_pressure_level.map_or_else(|| "unsupported".into(), |v| v.to_string())
    );
    println!(
        "{}",
        json_row(&Trial {
            source: &source,
            run: run_number,
            max_samples,
            worker_peak: kernel.maximum_resident_set_size_bytes,
            worker_peak_memory_footprint: kernel.peak_memory_footprint_bytes,
            worker_observed_high_water: worker_observed_high_water_bytes,
            worker_wall,
            frame_file_bytes,
            parent_before: parent_rss_before_bytes,
            parent_peak: parent_peak_rss_bytes,
            parent_read_wall,
            bytes_per_megapixel,
            observed_bytes_per_megapixel,
            provenance: &provenance,
            macos_memory_pressure_level,
            frame: &frame,
        })
    );
    Ok(())
}

#[derive(Default)]
struct KernelMetrics {
    maximum_resident_set_size_bytes: Option<u64>,
    peak_memory_footprint_bytes: Option<u64>,
}

// The worker peak is emitted by the RAW worker from `peak_rss.rs`. On Windows
// that is PeakWorkingSetSize via windows-sys `K32GetProcessMemoryInfo`, which is
// type-checked against x86_64-pc-windows-msvc and has never been run on
// Windows. The certutil spawn in `provenance` below is for hashing the worker
// binary, not for memory, and is left as is.
fn parse_kernel_metrics(stderr: &str) -> Result<KernelMetrics, String> {
    let maximum_resident_set_size_bytes = stderr.lines().find_map(|line| {
        line.trim()
            .strip_prefix("FOTELLA_PEAK_RSS_BYTES=")?
            .trim()
            .parse::<u64>()
            .ok()
            .filter(|&rss| rss > 0)
    });
    if maximum_resident_set_size_bytes.is_none() {
        return Err(format!("worker did not report a valid peak RSS:\n{stderr}"));
    }
    let peak_memory_footprint_bytes = stderr.lines().find_map(|line| {
        line.trim()
            .strip_prefix("FOTELLA_PEAK_FOOTPRINT_BYTES=")?
            .parse::<u64>()
            .ok()
            .filter(|&value| value > 0)
    });
    if cfg!(target_os = "macos") && peak_memory_footprint_bytes.is_none() {
        return Err(format!(
            "worker did not report a valid peak physical footprint:\n{stderr}"
        ));
    }
    Ok(KernelMetrics {
        maximum_resident_set_size_bytes,
        peak_memory_footprint_bytes,
    })
}

#[cfg(test)]
mod measurement_tests {
    use super::*;

    #[test]
    fn worker_peak_is_required_and_positive() {
        assert_eq!(
            parse_kernel_metrics(
                "log\nFOTELLA_PEAK_RSS_BYTES=123\nFOTELLA_PEAK_FOOTPRINT_BYTES=456\n"
            )
            .unwrap()
            .maximum_resident_set_size_bytes,
            Some(123)
        );
        for invalid in ["", "FOTELLA_PEAK_RSS_BYTES=0", "FOTELLA_PEAK_RSS_BYTES=no"] {
            assert!(parse_kernel_metrics(invalid).is_err());
        }
    }
}

struct Provenance {
    worker_path: PathBuf,
    worker_sha256: String,
    worker_mtime_unix_seconds: u64,
    worker_path_source: &'static str,
    repo_head: String,
    repo_head_commit_unix_seconds: u64,
}

fn provenance(worker: &Path) -> Result<Provenance, String> {
    let worker_path = worker
        .canonicalize()
        .map_err(|e| format!("resolving worker path {}: {e}", worker.display()))?;
    #[cfg(target_os = "macos")]
    let mut hash_command = {
        let mut command = Command::new("/usr/bin/shasum");
        command.args(["-a", "256"]);
        command
    };
    #[cfg(target_os = "linux")]
    let mut hash_command = Command::new("sha256sum");
    #[cfg(windows)]
    let mut hash_command = {
        let mut command = Command::new("certutil.exe");
        command.arg("-hashfile");
        command
    };
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    let mut hash_command: Command =
        return Err("worker hashing is unsupported on this platform".into());
    let hash = hash_command
        .arg(&worker_path)
        .args(if cfg!(windows) {
            &["SHA256"][..]
        } else {
            &[][..]
        })
        .output()
        .map_err(|e| format!("hashing worker {}: {e}", worker_path.display()))?;
    if !hash.status.success() {
        return Err(format!(
            "hashing worker {} failed: {}",
            worker_path.display(),
            String::from_utf8_lossy(&hash.stderr).trim()
        ));
    }
    // certutil's surrounding text may use the Windows console code page;
    // the SHA-256 digest itself is ASCII.
    let hash_output = String::from_utf8_lossy(&hash.stdout);
    let worker_sha256 = if cfg!(windows) {
        hash_output.lines().find_map(|line| {
            let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
            (compact.len() == 64 && compact.bytes().all(|b| b.is_ascii_hexdigit()))
                .then_some(compact.to_ascii_lowercase())
        })
    } else {
        hash_output
            .split_whitespace()
            .next()
            .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(str::to_string)
    }
    .ok_or_else(|| "hash tool emitted no SHA-256 digest".to_string())?;
    let worker_mtime_unix_seconds = std::fs::metadata(&worker_path)
        .and_then(|metadata| metadata.modified())
        .map_err(|e| format!("reading worker mtime {}: {e}", worker_path.display()))?
        .duration_since(UNIX_EPOCH)
        .map_err(|e| format!("worker mtime predates Unix epoch: {e}"))?
        .as_secs();
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| "cannot derive repo root from CARGO_MANIFEST_DIR".to_string())?;
    let head = Command::new("git")
        .arg("-C")
        .arg(repo)
        .arg("rev-parse")
        .arg("HEAD")
        .output()
        .map_err(|e| format!("reading repo HEAD: {e}"))?;
    if !head.status.success() {
        return Err(format!(
            "reading repo HEAD failed: {}",
            String::from_utf8_lossy(&head.stderr).trim()
        ));
    }
    let repo_head = String::from_utf8(head.stdout)
        .map_err(|_| "git emitted non-UTF-8 HEAD".to_string())?
        .trim()
        .to_string();
    let head_time = Command::new("git")
        .arg("-C")
        .arg(repo)
        .arg("show")
        .arg("-s")
        .arg("--format=%ct")
        .arg("HEAD")
        .output()
        .map_err(|e| format!("reading repo HEAD commit time: {e}"))?;
    if !head_time.status.success() {
        return Err(format!(
            "reading repo HEAD commit time failed: {}",
            String::from_utf8_lossy(&head_time.stderr).trim()
        ));
    }
    let repo_head_commit_unix_seconds = String::from_utf8(head_time.stdout)
        .map_err(|_| "git emitted non-UTF-8 HEAD commit time".to_string())?
        .trim()
        .parse::<u64>()
        .map_err(|_| "git emitted an invalid HEAD commit time".to_string())?;
    if worker_mtime_unix_seconds < repo_head_commit_unix_seconds {
        return Err(format!(
            "worker {} is stale: mtime {} predates HEAD {} commit time {}; rebuild it",
            worker_path.display(),
            worker_mtime_unix_seconds,
            repo_head,
            repo_head_commit_unix_seconds
        ));
    }
    Ok(Provenance {
        worker_path,
        worker_sha256,
        worker_mtime_unix_seconds,
        worker_path_source: if std::env::var_os("FOTELLA_RAW_WORKER").is_some() {
            "FOTELLA_RAW_WORKER"
        } else {
            "derived_release_path"
        },
        repo_head,
        repo_head_commit_unix_seconds,
    })
}

#[cfg(target_os = "macos")]
fn macos_memory_pressure_level() -> Option<i32> {
    let output = Command::new("/usr/sbin/sysctl")
        .arg("-n")
        .arg("kern.memorystatus_vm_pressure_level")
        .output()
        .ok()?;
    output.status.success().then_some(())?;
    String::from_utf8(output.stdout).ok()?.trim().parse().ok()
}

#[cfg(not(target_os = "macos"))]
fn macos_memory_pressure_level() -> Option<i32> {
    None
}

fn pixel_kind(frame: &RawFrame) -> u8 {
    match &frame.pixels {
        RawPixels::U16(_) => 0,
        RawPixels::F32(_) => 1,
    }
}

fn sample_until(pid: u32, stop: Arc<AtomicBool>) -> Option<u64> {
    let mut peak = None;
    while !stop.load(Ordering::Relaxed) {
        if let Some(rss) = resident_bytes(pid) {
            peak = Some(peak.map_or(rss, |old: u64| old.max(rss)));
        }
        std::thread::sleep(SAMPLE_INTERVAL);
    }
    peak
}

fn millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1_000.0
}

fn optional_u64(value: Option<u64>) -> String {
    value.map_or_else(|| "unsupported".into(), |v| v.to_string())
}

struct Trial<'a> {
    source: &'a Path,
    run: u32,
    max_samples: u64,
    worker_peak: Option<u64>,
    worker_peak_memory_footprint: Option<u64>,
    worker_observed_high_water: Option<u64>,
    worker_wall: Duration,
    frame_file_bytes: u64,
    parent_before: Option<u64>,
    parent_peak: Option<u64>,
    parent_read_wall: Duration,
    bytes_per_megapixel: Option<f64>,
    observed_bytes_per_megapixel: Option<f64>,
    provenance: &'a Provenance,
    macos_memory_pressure_level: Option<i32>,
    frame: &'a RawFrame,
}

fn json_row(trial: &Trial<'_>) -> String {
    let frame = trial.frame;
    let (photometric, cfa) = match &frame.layout {
        SampleLayout::Cfa(cfa) => (
            "Cfa",
            format!(
                "{{\"name\":{},\"width\":{},\"height\":{},\"colors\":{}}}",
                json_string(&cfa.name),
                cfa.width,
                cfa.height,
                json_u8s(&cfa.colors)
            ),
        ),
        SampleLayout::LinearRaw => ("LinearRaw", "null".into()),
        SampleLayout::BlackIsZero => ("BlackIsZero", "null".into()),
    };
    let (pixel_storage, sample_count) = match &frame.pixels {
        RawPixels::U16(values) => ("u16", values.len()),
        RawPixels::F32(values) => ("f32", values.len()),
    };
    let megapixels = f64::from(frame.width) * f64::from(frame.height) / 1_000_000.0;
    let matrices = frame
        .color_matrices
        .iter()
        .map(|matrix| {
            format!(
                "{{\"illuminant\":{},\"xyz_to_cam\":{}}}",
                matrix.illuminant,
                json_f32s(&matrix.xyz_to_cam)
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    format!(
        concat!(
            "{{\"source\":{},\"run\":{},\"max_samples\":{},",
            "\"worker_peak_rss_bytes\":{},\"worker_wall_ms\":{:.3},",
            "\"worker_kernel_max_rss_bytes\":{},",
            "\"worker_peak_memory_footprint_bytes\":{},",
            "\"worker_observed_high_water_bytes\":{},",
            "\"worker_bytes_per_megapixel\":{},\"frame_file_bytes\":{},",
            "\"worker_observed_bytes_per_megapixel\":{},",
            "\"parent_rss_before_bytes\":{},\"parent_peak_rss_bytes\":{},",
            "\"parent_read_wall_ms\":{:.3},\"width\":{},\"height\":{},",
            "\"decoded_megapixels\":{:.6},\"channels\":{},\"bits_per_sample\":{},",
            "\"pixel_kind\":{},",
            "\"photometric_interpretation\":{},\"cfa\":{},",
            "\"black_levels\":{},\"white_levels\":{},\"wb_coeffs\":{},",
            "\"color_matrices\":[{}],\"orientation\":{},\"make\":{},",
            "\"model\":{},\"pixel_storage\":{},\"sample_count\":{},",
            "\"worker_path\":{},\"worker_path_source\":{},",
            "\"worker_sha256\":{},\"worker_mtime_unix_seconds\":{},",
            "\"repo_head\":{},\"repo_head_commit_unix_seconds\":{},",
            "\"macos_memory_pressure_level\":{}}}"
        ),
        json_string(&trial.source.display().to_string()),
        trial.run,
        trial.max_samples,
        json_optional_u64(trial.worker_peak),
        millis(trial.worker_wall),
        json_optional_u64(trial.worker_peak),
        json_optional_u64(trial.worker_peak_memory_footprint),
        json_optional_u64(trial.worker_observed_high_water),
        json_optional_f64(trial.bytes_per_megapixel),
        trial.frame_file_bytes,
        json_optional_f64(trial.observed_bytes_per_megapixel),
        json_optional_u64(trial.parent_before),
        json_optional_u64(trial.parent_peak),
        millis(trial.parent_read_wall),
        frame.width,
        frame.height,
        megapixels,
        frame.channels,
        frame.bits_per_sample,
        pixel_kind(frame),
        json_string(photometric),
        cfa,
        json_f32s(&frame.black_levels),
        json_u32s(&frame.white_levels),
        json_f32s(&frame.wb_coeffs),
        matrices,
        frame.orientation,
        json_string(&frame.make),
        json_string(&frame.model),
        json_string(pixel_storage),
        sample_count,
        json_string(&trial.provenance.worker_path.display().to_string()),
        json_string(trial.provenance.worker_path_source),
        json_string(&trial.provenance.worker_sha256),
        trial.provenance.worker_mtime_unix_seconds,
        json_string(&trial.provenance.repo_head),
        trial.provenance.repo_head_commit_unix_seconds,
        trial
            .macos_memory_pressure_level
            .map_or_else(|| "null".into(), |value| value.to_string())
    )
}

fn json_optional_u64(value: Option<u64>) -> String {
    value.map_or_else(|| "null".into(), |v| v.to_string())
}

fn json_optional_f64(value: Option<f64>) -> String {
    value.map_or_else(|| "null".into(), |v| format!("{v:.6}"))
}

fn json_f32s(values: &[f32]) -> String {
    format!(
        "[{}]",
        values
            .iter()
            .map(|value| {
                if value.is_finite() {
                    value.to_string()
                } else {
                    "null".into()
                }
            })
            .collect::<Vec<_>>()
            .join(",")
    )
}

fn json_u32s(values: &[u32]) -> String {
    format!(
        "[{}]",
        values
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(",")
    )
}

fn json_u8s(values: &[u8]) -> String {
    format!(
        "[{}]",
        values
            .iter()
            .map(u8::to_string)
            .collect::<Vec<_>>()
            .join(",")
    )
}

fn json_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch.is_control() => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

#[cfg(target_os = "macos")]
fn resident_bytes(pid: u32) -> Option<u64> {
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

    let mut info = ProcTaskInfo::default();
    let expected = std::mem::size_of::<ProcTaskInfo>() as i32;
    // SAFETY: `info` is a live, correctly sized `repr(C)` buffer. The return
    // value must equal the requested size before the result is used.
    let read = unsafe { proc_pidinfo(pid as i32, 4, 0, &mut info, expected) };
    (read == expected).then_some(info.resident_size)
}

#[cfg(target_os = "linux")]
fn resident_bytes(pid: u32) -> Option<u64> {
    extern "C" {
        fn sysconf(name: std::ffi::c_int) -> std::ffi::c_long;
    }
    // SAFETY: `sysconf` takes an integer and has no memory-safety preconditions.
    let page = unsafe { sysconf(30) };
    let page = if page > 0 { page as u64 } else { 4096 };
    let statm = std::fs::read_to_string(format!("/proc/{pid}/statm")).ok()?;
    let resident: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
    resident.checked_mul(page)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn resident_bytes(_pid: u32) -> Option<u64> {
    None
}
