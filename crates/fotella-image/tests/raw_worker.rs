//! Tests for the RAW seam: the engine-free contract, the wire codec, and
//! process containment against the real `fotella-raw-worker` executable.
//! Tests that need a real DNG read its path from `FOTELLA_RAW_DNG`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use fotella_core::MemoryGovernor;
use fotella_image::raw::wire::{read_frame, write_frame};
use fotella_image::raw::{
    measured_decode_reservation, CfaPattern, ColorMatrix, DecoderIdentity, IsolatedRawDecoder,
    RawDecodeError, RawDecoder, RawFrame, RawPixels, SampleLayout, WorkerLimits,
};

const WORKER: &str = env!("CARGO_BIN_EXE_fotella-raw-worker");
static TEMP_ID: AtomicU64 = AtomicU64::new(0);

/// A decoder under its own test governor; every production decoder shares
/// the application's one governor through `with_governor`.
fn decoder(limits: WorkerLimits) -> IsolatedRawDecoder {
    IsolatedRawDecoder::with_governor(WORKER, limits, MemoryGovernor::new(1 << 30).unwrap())
}

fn real_dng() -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var_os("FOTELLA_RAW_DNG")?);
    p.exists().then_some(p)
}

/// Temp file removed on drop so tests clean up on every path.
struct Temp(PathBuf);
impl Temp {
    fn new(name: &str, bytes: &[u8]) -> Temp {
        let id = TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "fotella-raw-test-{}-{name}-{id}",
            std::process::id()
        ));
        std::fs::create_dir(&dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        Temp(p)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let _ = std::fs::remove_dir(self.0.parent().unwrap());
    }
}

fn synthetic_frame() -> RawFrame {
    RawFrame {
        width: 4,
        height: 2,
        bits_per_sample: 12,
        channels: 1,
        layout: SampleLayout::Cfa(CfaPattern {
            name: "RGGB".into(),
            width: 2,
            height: 2,
            colors: vec![0, 1, 1, 2],
        }),
        black_levels: vec![64.0],
        white_levels: vec![4095],
        wb_coeffs: [2.0, 1.0, 1.5, f32::NAN],
        color_matrices: vec![
            ColorMatrix {
                illuminant: 17,
                xyz_to_cam: vec![1.0; 9],
            },
            ColorMatrix {
                illuminant: 21,
                xyz_to_cam: vec![0.5; 9],
            },
        ],
        orientation: 6,
        make: "Stub".into(),
        model: "Synthetic".into(),
        pixels: RawPixels::U16((0..8).collect()),
    }
}

struct StubDecoder;
impl RawDecoder for StubDecoder {
    fn name(&self) -> &'static str {
        "stub"
    }
    fn decode(&self, _: &Path) -> Result<RawFrame, RawDecodeError> {
        Ok(synthetic_frame())
    }
}

#[test]
fn raw_contract_holds_without_a_decoder() {
    let dec: &dyn RawDecoder = &StubDecoder;
    let frame = dec.decode(Path::new("ignored")).unwrap();
    frame.validate().unwrap();

    let mut buf = Vec::new();
    write_frame(&mut buf, &frame).unwrap();
    let back = read_frame(&mut buf.as_slice(), 1000).unwrap();
    back.validate().unwrap();
    assert_eq!(back.layout, frame.layout);
    assert_eq!(back.pixels, frame.pixels);
    assert_eq!(back.color_matrices, frame.color_matrices);
    assert_eq!(back.orientation, 6);
    assert_eq!(
        (back.make.as_str(), back.model.as_str()),
        ("Stub", "Synthetic")
    );
    for i in 0..4 {
        assert_eq!(back.wb_coeffs[i].to_bits(), frame.wb_coeffs[i].to_bits());
    }
    assert!(back.wb_coeffs[3].is_nan());

    let mut f = synthetic_frame();
    f.pixels = RawPixels::U16(vec![0; 7]);
    assert!(matches!(f.validate(), Err(RawDecodeError::Contract(_))));
    let mut f = synthetic_frame();
    f.white_levels.clear();
    assert!(matches!(f.validate(), Err(RawDecodeError::Contract(_))));
    // No as-shot white balance (all NaN) is allowed; a partial NaN is not.
    let mut f = synthetic_frame();
    f.wb_coeffs = [f32::NAN; 4];
    f.validate().unwrap();
    f.wb_coeffs = [2.0, f32::NAN, 1.5, f32::NAN];
    assert!(matches!(f.validate(), Err(RawDecodeError::Contract(_))));
}

#[test]
fn wire_rejects_truncated_and_oversized_frames() {
    let mut buf = Vec::new();
    write_frame(&mut buf, &synthetic_frame()).unwrap();
    // Every strict prefix is rejected, never accepted or panicking.
    for cut in 0..buf.len() {
        assert!(
            read_frame(&mut &buf[..cut], 1000).is_err(),
            "prefix {cut} accepted"
        );
    }
    // Sample count above the caller's limit.
    assert!(read_frame(&mut buf.as_slice(), 7)
        .unwrap_err()
        .contains("exceeds"));
    // Trailing bytes.
    let mut extra = buf.clone();
    extra.push(0);
    assert!(read_frame(&mut extra.as_slice(), 1000)
        .unwrap_err()
        .contains("trailing"));
    // Bad magic.
    let mut bad = buf.clone();
    bad[0] = b'X';
    assert!(read_frame(&mut bad.as_slice(), 1000).is_err());
    // A string length field claiming 4 GiB is refused before allocating.
    let mut huge = buf.clone();
    // Offset of the CFA name length: magic 4 + version 4 + 4 u32 + tag 1.
    huge[25..29].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(read_frame(&mut huge.as_slice(), 1000)
        .unwrap_err()
        .contains("cap"));
}

#[test]
fn real_dng_decodes_with_levels_wb_and_matrix() {
    let Some(dng) = real_dng() else {
        eprintln!("skip: FOTELLA_RAW_DNG not set");
        return;
    };
    let governor = MemoryGovernor::new(1 << 30).unwrap();
    let managed =
        IsolatedRawDecoder::with_governor(WORKER, WorkerLimits::default(), governor.clone());
    let (source, report) = managed.decode_source(&dng).unwrap();
    assert_eq!(source.metadata.family, fotella_image::SourceFamily::Raw);
    assert!(!source.metadata.orientation_applied);
    let f = source
        .raw_frame()
        .expect("a RAW source holds the worker's frame");
    assert_eq!(
        (source.metadata.width, source.metadata.height),
        (f.width, f.height)
    );
    eprintln!(
        "elapsed={:?} peak_rss={:?}",
        report.elapsed, report.peak_rss_bytes
    );
    assert!(f.width > 0 && f.height > 0);
    assert!(f.bits_per_sample > 0);
    assert!(!f.black_levels.is_empty() && !f.white_levels.is_empty());
    let max_black = f.black_levels.iter().cloned().fold(f32::MIN, f32::max);
    assert!(f.white_levels.iter().all(|&w| w as f32 > max_black));
    assert!(f.wb_coeffs[..3].iter().all(|c| c.is_finite() && *c > 0.0));
    assert!(f
        .color_matrices
        .iter()
        .any(|m| m.xyz_to_cam.len() == 9 && m.xyz_to_cam.iter().any(|v| *v != 0.0)));
    assert!(f.orientation <= 8);
    f.validate().unwrap();
    let payload = match &f.pixels {
        RawPixels::U16(values) => values.len() as u64 * 2,
        RawPixels::F32(values) => values.len() as u64 * 4,
    };
    assert_eq!(governor.snapshot().active_bytes, payload);
    assert_eq!(
        report.authorized_bytes,
        report
            .probe_reservation_bytes
            .max(report.decode_reservation_bytes)
    );
    drop(source);
    let accounting = governor.snapshot();
    assert_eq!(accounting.active_bytes, 0);
    assert_eq!(accounting.granted_bytes, accounting.returned_bytes);
    assert_eq!(accounting.active_leases, 0);
}

/// The committed CC0 CR3 (see tests/fixtures/raw/PROVENANCE.md).
fn cr3_fixture() -> PathBuf {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/raw/canon-eos-r5-mark-ii-7884.cr3");
    assert!(
        fixture.is_file(),
        "the CR3 fixture is missing: {}",
        fixture.display()
    );
    fixture
}

/// Verify the worker binary's plain `decode` subcommand on the committed CR3.
#[test]
fn committed_cr3_fixture_decodes_at_the_worker_boundary() {
    let fixture = cr3_fixture();
    let out = Temp::new("cr3-frame.out", b"");
    let status = std::process::Command::new(WORKER)
        .arg("decode")
        .arg(&fixture)
        .arg(&out.0)
        .arg("2000000000")
        .status()
        .unwrap();
    assert!(status.success(), "the worker failed: {status:?}");
    let mut file = std::fs::File::open(&out.0).unwrap();
    let frame = read_frame(&mut file, 2_000_000_000).unwrap();
    assert!(frame.width > 0 && frame.height > 0);
    let samples = match &frame.pixels {
        RawPixels::U16(values) => values.len() as u64,
        RawPixels::F32(values) => values.len() as u64,
    };
    assert!(samples > 0);
    assert_eq!(
        samples,
        u64::from(frame.width) * u64::from(frame.height) * u64::from(frame.channels)
    );
    assert_eq!(
        (frame.make.as_str(), frame.model.as_str()),
        ("Canon", "Canon EOS R5m2")
    );
}

/// The same file is admitted by the measured managed path.
#[test]
fn committed_cr3_fixture_is_admitted_by_managed_reservation() {
    assert_direct_and_managed(&cr3_fixture(), DecoderIdentity::Cr3);
}

fn assert_direct_and_managed(path: &Path, identity: DecoderIdentity) {
    let out = Temp::new("measured-frame.out", b"");
    let status = std::process::Command::new(WORKER)
        .arg("decode")
        .arg(path)
        .arg(&out.0)
        .arg("400000000")
        .status()
        .unwrap();
    assert!(
        status.success(),
        "direct worker failed for {}: {status}",
        path.display()
    );
    let direct = read_frame(&mut std::fs::File::open(&out.0).unwrap(), 400_000_000).unwrap();
    let (managed, report) = decoder(WorkerLimits::default())
        .decode_leased_with_report(path)
        .unwrap();
    assert_eq!(report.decoder_identity, Some(identity));
    // MEASURED_KEYS is recomputed from results.tsv by a unit test, so this cannot drift.
    let reservation =
        measured_decode_reservation(identity).expect("no measured key for this decoder identity");
    assert_eq!(report.decode_reservation_bytes, reservation);
    assert_eq!(
        (managed.width, managed.height, managed.channels),
        (direct.width, direct.height, direct.channels)
    );
    assert_eq!(managed.pixels, direct.pixels);
}

fn corpus_sample(name: &str) -> PathBuf {
    let root = std::env::var_os("FOTELLA_RAW_CORPUS")
        .expect("set FOTELLA_RAW_CORPUS to the verified 2026-11-03 corpus");
    let path = PathBuf::from(root).join("cc0").join(name);
    assert!(path.is_file(), "missing corpus sample: {}", path.display());
    path
}

macro_rules! measured_corpus_admission {
    ($name:ident, $file:literal, $identity:ident) => {
        #[test]
        #[ignore = "requires the verified 2026-11-03 RAW corpus"]
        fn $name() {
            assert_direct_and_managed(&corpus_sample($file), DecoderIdentity::$identity);
        }
    };
}

/// Full-frame CR3 end to end through the managed path. These samples are not yet
/// in a corpus release: results.tsv records their digests and source addresses.
#[test]
#[ignore = "set FOTELLA_RAW_FULLFRAME to a directory holding the full-frame CR3 samples"]
fn full_frame_cr3_measured_reservation_admits_worker_decode() {
    let root = PathBuf::from(
        std::env::var_os("FOTELLA_RAW_FULLFRAME").expect("set FOTELLA_RAW_FULLFRAME"),
    );
    for name in [
        "canon-eos-r5-4693.cr3",
        "canon-eos-r5-4698.cr3",
        "canon-eos-r5-mark-ii-7881.cr3",
        "canon-eos-r5-mark-ii-7882.cr3",
    ] {
        assert_direct_and_managed(&root.join(name), DecoderIdentity::Cr3);
    }
}

measured_corpus_admission!(
    nef_measured_reservation_admits_worker_decode,
    "nikon-d850-1835.nef",
    Nef
);
measured_corpus_admission!(
    arw_measured_reservation_admits_worker_decode,
    "sony-ilce-7m3-2415.arw",
    Arw
);
measured_corpus_admission!(
    rw2_measured_reservation_admits_worker_decode,
    "panasonic-dc-gh5-1516.rw2",
    Rw2
);
measured_corpus_admission!(
    orf_measured_reservation_admits_worker_decode,
    "om-system-om-1-5283.orf",
    Orf
);
measured_corpus_admission!(
    pef_measured_reservation_admits_worker_decode,
    "pentax-k-70-1141.pef",
    Pef
);

#[test]
fn incomplete_dng_is_a_decode_error_not_a_crash() {
    let Some(dng) = real_dng() else {
        eprintln!("skip: FOTELLA_RAW_DNG not set");
        return;
    };
    let bytes = std::fs::read(&dng).unwrap();
    let t = Temp::new("truncated.dng", &bytes[..bytes.len().min(1 << 20)]);
    let r = decoder(WorkerLimits::default()).decode_leased_with_report(&t.0);
    assert!(matches!(r, Err(RawDecodeError::Decode { .. })), "got {r:?}");
}

#[test]
fn garbage_raw_is_a_decode_error_at_worker_boundary() {
    let mut bytes = b"II*\0".to_vec();
    bytes.extend((0..400u32).map(|i| (i.wrapping_mul(7919) >> 3) as u8));
    let t = Temp::new("x.dng", &bytes);
    let governor = MemoryGovernor::new(1 << 30).unwrap();
    let d = IsolatedRawDecoder::with_governor(WORKER, WorkerLimits::default(), governor.clone());
    let r = d.decode_leased_with_report(&t.0);
    // Either rawler returns an error (exit 2 -> Decode) or it panics, which the
    // adapter also reports as Decode. A crash exit would show as WorkerCrashed.
    assert!(matches!(r, Err(RawDecodeError::Decode { .. })), "got {r:?}");
    let accounting = governor.snapshot();
    assert_eq!(accounting.active_bytes, 0);
    assert_eq!(accounting.granted_bytes, accounting.returned_bytes);
    assert_eq!(accounting.active_leases, 0);
}

#[test]
fn worker_death_is_reported_as_decode_error() {
    let d = decoder(WorkerLimits::default());
    for probe in ["panic", "abort"] {
        let r = d.run_probe(&[probe]);
        assert!(
            matches!(r, Err(RawDecodeError::WorkerCrashed { .. })),
            "{probe}: {r:?}"
        );
    }
}

/// The worker installs the panic hook, so a panic's message reaches its own
/// log file even though the parent discards stderr on a crash exit. An
/// `abort` is not a panic and leaves no record.
#[test]
fn worker_panic_message_reaches_the_panic_log() {
    let log = std::env::temp_dir().join(format!(
        "fotella-raw-worker-hook-test-{}.log",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&log);
    let run = |probe: &str| {
        std::process::Command::new(WORKER)
            .args(["probe", probe])
            .env("FOTELLA_RAW_WORKER_PROBES", "1")
            .env(fotella_core::panic_log::PANIC_LOG_ENV, &log)
            .output()
            .unwrap()
    };
    let out = run("panic");
    assert_eq!(out.status.code(), Some(101), "a panic still exits 101");
    let text = std::fs::read_to_string(&log).expect("the hook wrote the log");
    assert!(text.contains("=== fotella-raw-worker panic:"), "{text}");
    assert!(text.contains("intentional containment probe"), "{text}");
    assert!(text.contains("fotella-raw-worker.rs:"), "{text}");
    std::fs::remove_file(&log).unwrap();

    let out = run("abort");
    // Unix ends an abort on SIGABRT. Windows hosts observed 0xC0000409,
    // but Rust does not promise a specific Windows exit code.
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(
            out.status.signal(),
            Some(6),
            "abort ends on SIGABRT: {:?}",
            out.status
        );
    }
    #[cfg(windows)]
    assert!(
        !out.status.success(),
        "abort exits abnormally: {:?}",
        out.status
    );
    assert!(
        !log.exists(),
        "an abort is not a panic, so nothing is logged"
    );
}

#[test]
fn worker_timeout_is_enforced() {
    let d = decoder(WorkerLimits {
        timeout: Duration::from_millis(300),
        ..Default::default()
    });
    let t = Instant::now();
    let r = d.run_probe(&["hang"]);
    assert!(
        matches!(r, Err(RawDecodeError::Timeout { .. })),
        "got {r:?}"
    );
    assert!(t.elapsed() < Duration::from_secs(5));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn worker_memory_ceiling_is_enforced() {
    let limit = 128u64 << 20;
    let d = decoder(WorkerLimits {
        timeout: Duration::from_secs(20),
        ..Default::default()
    });
    match d.run_probe_with_ceiling(&["allocate", "512"], limit) {
        Err(RawDecodeError::MemoryCeiling {
            peak_bytes,
            limit_bytes,
            ..
        }) => {
            assert_eq!(limit_bytes, limit);
            assert!(peak_bytes > limit_bytes);
        }
        other => panic!("expected MemoryCeiling, got {other:?}"),
    }
}

#[test]
fn oversized_file_is_refused_before_spawn() {
    let t = Temp::new("big.dng", &[0u8; 64]);
    // The worker path does not exist: TooLarge proves nothing was spawned.
    let d = IsolatedRawDecoder::with_governor(
        "/nonexistent/worker",
        WorkerLimits {
            max_file_bytes: 10,
            ..Default::default()
        },
        MemoryGovernor::new(1 << 30).unwrap(),
    );
    assert!(matches!(
        d.decode_leased_with_report(&t.0),
        Err(RawDecodeError::TooLarge { .. })
    ));
}

/// Throwaway: cost of process isolation versus an in-process decode.
#[test]
#[ignore]
fn measure_isolation_cost() {
    use fotella_image::raw::RawlerDecoder;
    let Some(dng) = real_dng() else {
        eprintln!("skip: FOTELLA_RAW_DNG not set");
        return;
    };
    let iso = decoder(WorkerLimits::default());
    let n = 10;
    let t = Instant::now();
    for _ in 0..n {
        iso.decode_leased_with_report(&dng).unwrap();
    }
    let iso_ms = t.elapsed().as_secs_f64() * 1000.0 / n as f64;
    let t = Instant::now();
    for _ in 0..n {
        RawlerDecoder.decode(&dng).unwrap();
    }
    let in_ms = t.elapsed().as_secs_f64() * 1000.0 / n as f64;
    eprintln!(
        "isolated={iso_ms:.1}ms in_process={in_ms:.1}ms difference={:.1}ms",
        iso_ms - in_ms
    );
}
