//! Increment 7 acceptance: a hundred-megapixel frame stays inside the budget.
//!
//! One contiguous float RGBA frame of 100,000,000 pixels is 1,600,000,000
//! bytes, and the 11808 x 8754 RAF frame is 1,653,875,712 bytes. Under a 1 GiB
//! budget neither can be admitted contiguous, so these tests can only pass by
//! planning, executing the plan through spilled tiles, and streaming the
//! export.
//!
//! Each case runs as three processes, all this test binary:
//!
//! - the governed child plans the job, executes the accepted plan, and checks
//!   that the measured lease peak equals the plan's peak, stays at or below
//!   the budget, and that every lease came back: active bytes zero, granted
//!   bytes equal to returned bytes, no lease open, no spill file left. It reports
//!   its own peak resident memory after the governed job and its assertions, before test
//!   teardown. The parent requires the measured peak to be at or below the
//!   budget too;
//! - the oracle child renders and exports the same job on the contiguous
//!   path with an unbounded governor. It is the reference, not the system
//!   under test, and its multi-gigabyte working set never shares a process
//!   with the governed run;
//! - the parent compares the two PNGs byte for byte and fails on any
//!   difference, reporting the first differing offset.
//!
//! Every file a case writes (spill tiles, the RAW worker's frame file and both
//! PNGs) lands in a working directory the parent creates exclusively, and the
//! exports are opened with `create_new`, so a file placed there by hand makes
//! the export fail instead of satisfying the comparison.
//!
//! The RSS measurement is mandatory: without a peak figure the case fails. A parent test
//! also fails when the role variable is already set in its environment,
//! because the child roles would otherwise turn every case into an early return.
//!
//! The metadata-bomb case carries metadata from a PNG whose compressed XMP
//! inflates past the whole budget. It needs no oracle: the export must be
//! refused, with every lease returned and the process below the budget.
//!
//! The RAF case runs only when `FOTELLA_RAW_RAF` names an existing file. It
//! finds the worker through `FOTELLA_RAW_WORKER` (an absolute path: cargo runs
//! this test from `crates/fotella-edit/`) or next to the test binary, where
//! `cargo test --workspace` builds it.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[path = "../../fotella-image/src/peak_rss.rs"]
mod peak_rss;

use fotella_core::{MemoryError, MemoryGovernor, MemoryKind, PixelPath, PressureStep};
use fotella_edit::{
    execute_plan, plan_float_work, render_linear_diagnostic, EditError, ExportTarget, FloatStack,
    FloatWork, Op, Output, StackRecord,
};
use fotella_export::{export_linear, ExportFormat, MetadataPolicy};
use fotella_image::raw::{develop, plan as raw_plan, RawTileSource};
use fotella_image::tiled::{FnTileSource, TileSource};
use fotella_image::{IsolatedRawDecoder, LinearImage, SourceColour, WorkerLimits};

const BUDGET: u64 = 1 << 30;
const SOURCE_ID: u64 = 0xF07E_11A6_0000_0100;
const ROLE: &str = "FOTELLA_INC7_ROLE";
const DIR: &str = "FOTELLA_INC7_DIR";
const SYNTHETIC: (u32, u32) = (10_000, 10_000);

/// Both cases are large; running them one at a time keeps the machine inside
/// its memory while each spawns its children.
static SERIAL: Mutex<()> = Mutex::new(());

/// A stack with a neighbourhood operation (sharpen reads one pixel on each
/// side, so tiles need a halo) and a pixel-local one.
static STACK: LazyLock<StackRecord> = LazyLock::new(|| {
    StackRecord::V2(FloatStack::from_ops([Op::Exposure(0.3), Op::Sharpen(0.8)]).unwrap())
});

/// The synthetic linear-light frame, a pure function of position: gradients,
/// a fine pattern sharpen has something to do with, and coarse blocks.
fn synthetic_pixel(x: u32, y: u32, w: u32, h: u32) -> [f32; 4] {
    let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
    [
        0.05 + 0.85 * fx + 0.1 * ((x * 7 + y * 3) % 11) as f32 / 11.0,
        0.08 + 0.8 * fy + 0.1 * ((x ^ y) & 15) as f32 / 15.0,
        0.45 * (1.0 - fx) + 0.3 * (((x / 37 + y / 53) & 1) as f32),
        1.0,
    ]
}

/// Free bytes on the filesystem holding `dir`, read from `df -k`.
#[cfg(not(windows))]
fn available_bytes(dir: &Path) -> u64 {
    let out = Command::new("df").arg("-k").arg(dir).output().unwrap();
    assert!(out.status.success(), "df failed");
    let text = String::from_utf8(out.stdout).unwrap();
    let line = text.lines().nth(1).expect("df data line");
    let kib: u64 = line
        .split_whitespace()
        .nth(3)
        .expect("df available column")
        .parse()
        .unwrap();
    kib * 1024
}

#[cfg(windows)]
fn available_bytes(dir: &Path) -> u64 {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(
            dir: *const u16,
            available: *mut u64,
            total: *mut u64,
            free: *mut u64,
        ) -> i32;
    }
    // A trailing separator is required when the temporary directory is on a UNC share.
    let path: Vec<u16> = dir
        .join("")
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    let mut available = 0;
    // SAFETY: path is NUL terminated and available points to writable storage.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            path.as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    assert_ne!(
        ok,
        0,
        "GetDiskFreeSpaceExW failed: {}",
        std::io::Error::last_os_error()
    );
    available
}

/// Emit the kernel's high-water mark after the governed work has completed.
fn report_child_peak_rss() {
    println!(
        "FOTELLA_PEAK_RSS_BYTES={}",
        peak_rss::peak_rss_bytes().expect("mandatory child peak RSS")
    );
}

/// The case's own working directory, created exclusively by the parent and
/// removed when the parent is done. Children receive it through [`DIR`] and
/// its `tmp` subdirectory through the platform's temp environment variables.
struct WorkDir {
    root: PathBuf,
}

impl WorkDir {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "fotella-increment7-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir(&root).expect("working directory must not already exist");
        std::fs::create_dir(root.join("tmp")).unwrap();
        Self { root }
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// In a child: the working directory the parent made, with the spill
/// directory checked to be the process temporary directory.
fn child_dir() -> PathBuf {
    let root = PathBuf::from(std::env::var_os(DIR).expect("child needs its working directory"));
    assert_eq!(
        std::env::temp_dir(),
        root.join("tmp"),
        "spills must land in the case"
    );
    root
}

fn spill_entries(root: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(root.join("tmp"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect()
}

fn raw_worker() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("FOTELLA_RAW_WORKER") {
        return Some(PathBuf::from(path));
    }
    // target/<profile>/deps/<test> -> target/<profile>/fotella-raw-worker
    let exe = std::env::current_exe().ok()?;
    let candidate = exe.parent()?.parent()?.join(format!(
        "fotella-raw-worker{}",
        std::env::consts::EXE_SUFFIX
    ));
    candidate.exists().then_some(candidate)
}

/// A parent test runs only as the parent. Children are started with
/// `--exact` on a child test, so a role variable seen here was inherited from
/// the environment, and returning early would let Cargo report a pass for a
/// test that never ran.
fn assert_parent() {
    if let Some(role) = std::env::var_os(ROLE) {
        panic!(
            "{ROLE} is set to {role:?} in the parent's environment; unset it, or the \
             acceptance cases would pass without running"
        );
    }
}

/// Run the child, requiring its own peak measurement when requested.
fn run_child(name: &str, role: &str, work: &WorkDir, measure: bool) -> Option<u64> {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", name, "--nocapture", "--test-threads=1"])
        .env(ROLE, role)
        .env(DIR, &work.root)
        .env("TMPDIR", work.root.join("tmp"))
        .env("TMP", work.root.join("tmp"))
        .env("TEMP", work.root.join("tmp"));
    if let Some(worker) = raw_worker() {
        command.env("FOTELLA_RAW_WORKER", worker);
    }
    let out = command.output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    print!("{stdout}");
    assert!(out.status.success(), "{role} child failed:\n{stderr}");
    if !measure {
        return None;
    }
    let rss = stdout
        .lines()
        .find_map(|line| {
            line.split_once("FOTELLA_PEAK_RSS_BYTES=")?
                .1
                .trim()
                .parse::<u64>()
                .ok()
        })
        .filter(|&rss| rss > 0)
        .expect("governed child must report its peak resident memory");
    println!("{role}: child peak RSS {rss} bytes");
    Some(rss)
}

/// Compare two files byte for byte in chunks, so the comparison itself holds
/// little memory, and fail at the first difference.
fn assert_same_bytes(label: &str, a: &Path, b: &Path) -> u64 {
    let (la, lb) = (
        std::fs::metadata(a).unwrap().len(),
        std::fs::metadata(b).unwrap().len(),
    );
    assert_eq!(la, lb, "{label}: PNG lengths differ ({la} vs {lb})");
    let mut fa = std::fs::File::open(a).unwrap();
    let mut fb = std::fs::File::open(b).unwrap();
    let (mut ba, mut bb) = (vec![0u8; 1 << 20], vec![0u8; 1 << 20]);
    let mut offset = 0u64;
    loop {
        let n = fa.read(&mut ba).unwrap();
        if n == 0 {
            break;
        }
        fb.read_exact(&mut bb[..n]).unwrap();
        if let Some(i) = ba[..n].iter().zip(&bb[..n]).position(|(x, y)| x != y) {
            panic!(
                "{label}: PNGs differ at byte offset {}: {} vs {}",
                offset + i as u64,
                ba[i],
                bb[i]
            );
        }
        offset += n as u64;
    }
    la
}

/// Require the governed child's measured peak to be at or below the budget.
fn run_governed(label: &str, governed: &str, work: &WorkDir) {
    let rss = run_child(governed, &format!("{label}-governed"), work, true)
        .expect("run_child measures or fails");
    println!("{label}: governed process peak RSS {rss} bytes, budget {BUDGET}");
    assert!(
        rss <= BUDGET,
        "{label}: governed process RSS {rss} over the budget"
    );
}

/// The parent's half of a case: run both children, then compare strictly.
fn run_case(label: &str, governed: &str, oracle: &str) {
    let work = WorkDir::new(label);
    run_governed(label, governed, &work);
    run_child(oracle, &format!("{label}-oracle"), &work, false);
    let len = assert_same_bytes(
        label,
        &work.root.join("tiled.png"),
        &work.root.join("contiguous.png"),
    );
    println!("{label}: tiled.png and contiguous.png are byte-identical, {len} bytes");
}

/// Plan the job, execute the accepted plan under `governor`, and check the
/// plan and the accounting. `retained` is what the source already holds
/// leased.
fn governed_job(
    label: &str,
    root: &Path,
    governor: &MemoryGovernor,
    source: &mut dyn TileSource,
    retained: u64,
) {
    let (w, h) = source.dimensions();
    let contiguous = u64::from(w) * u64::from(h) * 16;
    println!("{label}: {w} x {h}, contiguous float RGBA {contiguous} bytes, budget {BUDGET}");
    assert!(contiguous > BUDGET);
    assert!(
        governor
            .try_acquire(MemoryKind::CpuPixels, contiguous)
            .is_err(),
        "{label}: the contiguous frame must not be admissible"
    );

    let tiled_png = root.join("tiled.png");
    let target = ExportTarget {
        format: ExportFormat::Png,
        path: &tiled_png,
        source_colour: &SourceColour::AssumedSrgb,
        metadata: MetadataPolicy::Strip(&tiled_png),
    };
    let shape = Some(target.shape().unwrap());
    let available = available_bytes(&root.join("tmp"));
    let (plan, short, interactive) = {
        let work = |interactive, export, available_temporary_bytes| FloatWork {
            record: &STACK,
            source: &*source,
            retained_bytes: retained,
            interactive,
            export,
            available_temporary_bytes,
        };
        let plan = plan_float_work(&work(false, shape, available), governor).unwrap();
        let needed = plan
            .steps
            .iter()
            .find_map(|s| match s {
                PressureStep::SpillIntermediates { temporary_bytes } => Some(*temporary_bytes),
                _ => None,
            })
            .unwrap_or(1);
        // A smaller edge can spill less (79 tiles of 128 cover 10112 px, not
        // 10240), so one byte short only moves the plan to a smaller edge.
        // With half the disk no edge fits and the typed error names the
        // first edge that fits memory.
        let short = plan_float_work(&work(false, shape, needed / 2), governor);
        let interactive = plan_float_work(&work(true, None, available), governor).unwrap();
        (plan, short, interactive)
    };
    println!("{label}: export plan {plan:?}");
    let Some(PressureStep::SpillIntermediates { temporary_bytes }) = plan
        .steps
        .iter()
        .find(|s| matches!(s, PressureStep::SpillIntermediates { .. }))
        .cloned()
    else {
        panic!("{label}: no spill step in {plan:?}");
    };
    let PixelPath::Tiled { edge, halo } = plan.path else {
        panic!("{label}: not tiled: {plan:?}");
    };
    assert_eq!(halo, 1, "{label}: sharpen is the widest pass");
    // Sharpen holds its input and output spills at once: two frames of tiles.
    let frame =
        u64::from(w.div_ceil(edge)) * u64::from(h.div_ceil(edge)) * u64::from(edge).pow(2) * 16;
    assert_eq!(temporary_bytes, 2 * frame);
    assert!(plan.peak_bytes + retained <= BUDGET);
    assert_eq!(
        plan.steps,
        vec![
            PressureStep::EvictDecodedPreviewsAndResidentThumbnails,
            PressureStep::SerializeDecodeAndRender,
            PressureStep::UseTiles { edge, halo },
            PressureStep::SpillIntermediates { temporary_bytes },
            PressureStep::StreamFullResolutionExport,
        ]
    );
    assert_eq!(plan.preview_label(), None);

    println!("{label}: export plan with half the disk it needs {short:?}");
    assert_eq!(
        short.unwrap_err(),
        EditError::Memory(MemoryError::InsufficientTemporaryDisk {
            required_bytes: temporary_bytes,
            available_bytes: temporary_bytes / 2,
        })
    );

    println!(
        "{label}: interactive plan {interactive:?}, label {:?}",
        interactive.preview_label()
    );
    assert!(matches!(interactive.path, PixelPath::Proxy { .. }));
    assert!(interactive.peak_bytes + retained <= BUDGET);
    assert!(interactive
        .preview_label()
        .is_some_and(|l| l.contains("memory proxy")));

    let before = governor.snapshot();
    let started = Instant::now();
    let done = execute_plan(&STACK, &plan, source, SOURCE_ID, governor, Some(target)).unwrap();
    println!(
        "{label}: executed {:?} in {:.1?}",
        done.performed,
        started.elapsed()
    );
    assert!(matches!(done.output, Output::Exported(_)));
    assert_eq!(
        done.performed, plan.steps,
        "{label}: every planned step ran"
    );
    let snap = governor.snapshot();
    println!("{label}: governor after the executed plan {snap:?}");
    assert!(snap.peak_bytes <= BUDGET, "{label}: peak over budget");
    assert_eq!(
        snap.peak_bytes,
        before.active_bytes + plan.peak_bytes,
        "{label}: the measured peak is the planned peak"
    );
    assert_eq!(
        snap.active_bytes, before.active_bytes,
        "{label}: leases outstanding"
    );
    assert_eq!(
        snap.active_leases, before.active_leases,
        "{label}: leases open"
    );
    assert!(
        spill_entries(root).is_empty(),
        "{label}: spill files left behind: {:?}",
        spill_entries(root)
    );
}

fn assert_fully_settled(label: &str, governor: &MemoryGovernor) {
    let snap = governor.snapshot();
    println!("{label}: governor at the end {snap:?}");
    assert_eq!(snap.active_bytes, 0, "{label}: bytes outstanding");
    assert_eq!(
        snap.granted_bytes, snap.returned_bytes,
        "{label}: granted != returned"
    );
    assert_eq!(snap.active_leases, 0, "{label}: leases open");
}

/// The oracle: contiguous render and export, unbounded, in its own process.
fn oracle_export(label: &str, root: &Path, reference: LinearImage) {
    let started = Instant::now();
    let rendered = render_linear_diagnostic(&STACK, reference, SOURCE_ID).unwrap();
    let contiguous_png = root.join("contiguous.png");
    let unbounded = MemoryGovernor::new(u64::MAX).unwrap();
    export_linear(
        &rendered,
        &SourceColour::AssumedSrgb,
        ExportFormat::Png,
        &contiguous_png,
        MetadataPolicy::Strip(&contiguous_png),
        &unbounded,
    )
    .unwrap();
    println!("{label}: contiguous oracle {:.1?}", started.elapsed());
}

#[test]
fn hundred_megapixel_image_stays_within_budget() {
    assert_parent();
    // The hosted Windows runner did not finish this case inside the 45 minute job
    // limit (run 45111793656 on main). macOS and Linux CI still run it, and a
    // Windows host outside GitHub Actions (the LAN leg) still runs it.
    if cfg!(windows) && std::env::var_os("GITHUB_ACTIONS").is_some_and(|v| v == "true") {
        eprintln!("skipped: hosted Windows CI runner (GITHUB_ACTIONS=true)");
        return;
    }
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    assert_eq!(u64::from(SYNTHETIC.0) * u64::from(SYNTHETIC.1), 100_000_000);
    run_case(
        "synthetic",
        "synthetic_governed_child",
        "synthetic_oracle_child",
    );
}

/// Child process: the governed synthetic run. Returns at once unless the
/// parent started this process for it.
#[test]
fn synthetic_governed_child() {
    if std::env::var(ROLE).as_deref() != Ok("synthetic-governed") {
        return;
    }
    let root = child_dir();
    let (w, h) = SYNTHETIC;
    let governor = MemoryGovernor::new(BUDGET).unwrap();
    let mut source = FnTileSource::new(w, h, move |x, y| synthetic_pixel(x, y, w, h));
    governed_job("synthetic", &root, &governor, &mut source, 0);
    assert_fully_settled("synthetic", &governor);
    report_child_peak_rss();
}

/// Child process: the contiguous synthetic oracle.
#[test]
fn synthetic_oracle_child() {
    if std::env::var(ROLE).as_deref() != Ok("synthetic-oracle") {
        return;
    }
    let root = child_dir();
    let (w, h) = SYNTHETIC;
    let mut pixels = Vec::with_capacity((w as usize) * (h as usize));
    for y in 0..h {
        for x in 0..w {
            pixels.push(synthetic_pixel(x, y, w, h));
        }
    }
    let reference = LinearImage::from_linear_rgba(w, h, pixels).unwrap();
    oracle_export("synthetic", &root, reference);
}

fn raf() -> Option<PathBuf> {
    let raf = PathBuf::from(std::env::var_os("FOTELLA_RAW_RAF")?);
    raf.exists().then_some(raf)
}

fn raf_decoder(governor: &MemoryGovernor) -> IsolatedRawDecoder {
    let worker = raw_worker().filter(|w| w.exists()).expect("worker");
    let limits = WorkerLimits {
        timeout: Duration::from_secs(600),
        ..WorkerLimits::default()
    };
    IsolatedRawDecoder::with_governor(&worker, limits, governor.clone())
}

#[test]
fn hundred_megapixel_raf_stays_within_budget() {
    assert_parent();
    let Some(raf) = raf() else {
        eprintln!("skipped: FOTELLA_RAW_RAF is not set or does not exist");
        return;
    };
    if raw_worker().filter(|w| w.exists()).is_none() {
        eprintln!("skipped: no fotella-raw-worker; set FOTELLA_RAW_WORKER or run the workspace");
        return;
    }
    println!("raf: {}", raf.display());
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    run_case("raf", "raf_governed_child", "raf_oracle_child");
}

/// Child process: decode the RAF under the governor and run the plan with the
/// decoded frame's lease retained.
#[test]
fn raf_governed_child() {
    if std::env::var(ROLE).as_deref() != Ok("raf-governed") {
        return;
    }
    let root = child_dir();
    let raf = raf().expect("RAF");
    let governor = MemoryGovernor::new(BUDGET).unwrap();
    let decoder = raf_decoder(&governor);
    let started = Instant::now();
    let (frame, report) = decoder.decode_leased_with_report(&raf).unwrap();
    println!(
        "raf: decoded {} x {} in {:.1?}, worker peak rss {:?}, authorized {} bytes, frame lease {} bytes",
        frame.width,
        frame.height,
        started.elapsed(),
        report.peak_rss_bytes,
        report.authorized_bytes,
        frame.leased_bytes()
    );
    let recipe = raw_plan(&frame, decoder.name()).unwrap();
    let mut source = RawTileSource::new(&frame, &recipe).unwrap();
    let (w, h) = source.dimensions();
    assert_eq!(u64::from(w) * u64::from(h), 103_367_232);
    governed_job("raf", &root, &governor, &mut source, frame.leased_bytes());
    drop(frame);
    assert_fully_settled("raf", &governor);
    report_child_peak_rss();
}

/// Child process: the contiguous RAF oracle, decoded again outside the
/// governor and developed with the same recipe.
#[test]
fn raf_oracle_child() {
    if std::env::var(ROLE).as_deref() != Ok("raf-oracle") {
        return;
    }
    let root = child_dir();
    let raf = raf().expect("RAF");
    let governor = MemoryGovernor::new(u64::MAX).unwrap();
    let decoder = raf_decoder(&governor);
    let (frame, _) = decoder.decode_unleased_diagnostic(&raf).unwrap();
    let recipe = raw_plan(&frame, decoder.name()).unwrap();
    let reference = develop(&frame, &recipe).unwrap();
    drop(frame);
    oracle_export("raf", &root, reference);
}

/// What the metadata bomb inflates to: 1,342,177,280 bytes of spaces, more
/// than the whole budget, from roughly a megabyte of zlib.
const BOMB_INFLATED_MIB: u64 = 1280;

/// The valid compressed iTXt payload the same case carries: 2 MiB of UTF-8
/// spaces, not XMP markup, which the reader requires only to be UTF-8.
const CARRIED_XMP_MIB: u64 = 2;

/// A zlib stream that inflates to `mib` MiB of ASCII spaces, built without
/// holding the plaintext. One 1 MiB block compressed after a window already
/// full of spaces is valid wherever that window holds, so it is repeated;
/// a final empty block and the Adler-32 of the whole plaintext close it.
fn spaces_zlib(mib: u64) -> Vec<u8> {
    use flate2::{Compress, Compression, FlushCompress};
    assert!(mib >= 2, "the stream is one leading block and its repeats");
    let block = vec![b' '; 1 << 20];
    let mut z = Compress::new(Compression::best(), true);
    let flushed = |z: &mut Compress| {
        let before = z.total_in();
        let mut out = Vec::with_capacity(1 << 16);
        z.compress_vec(&block, &mut out, FlushCompress::Sync)
            .unwrap();
        assert_eq!(z.total_in() - before, 1 << 20, "the block went in whole");
        out
    };
    let mut stream = flushed(&mut z);
    let repeat = flushed(&mut z);
    for _ in 2..=mib {
        stream.extend_from_slice(&repeat);
    }
    // BFINAL set, fixed Huffman, end of block: what zlib's finish writes
    // after a sync flush.
    stream.extend_from_slice(&[0x03, 0x00]);
    let n = u128::from(mib) << 20;
    let c = u128::from(b' ');
    let a = (1 + n * c) % 65521;
    let b = (n + c * n * (n + 1) / 2) % 65521;
    stream.extend_from_slice(&(((b << 16) | a) as u32).to_be_bytes());
    stream
}

fn png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&u32::try_from(data.len()).unwrap().to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc = crc32fast::Hasher::new();
    crc.update(kind);
    crc.update(data);
    out.extend_from_slice(&crc.finalize().to_be_bytes());
}

/// A 1 x 1 PNG whose XMP is a compressed iTXt chunk after the pixel data,
/// where a reader finds it only by walking the whole file.
fn png_with_compressed_xmp(path: &Path, zlib: &[u8]) {
    let mut pixel = Vec::new();
    image::RgbaImage::from_pixel(1, 1, image::Rgba([1, 2, 3, 255]))
        .write_to(
            &mut std::io::Cursor::new(&mut pixel),
            image::ImageFormat::Png,
        )
        .unwrap();
    let iend = pixel.len() - 12;
    assert_eq!(&pixel[iend + 4..iend + 8], b"IEND");
    // Keyword, then: compressed, zlib, no language tag, no translated keyword.
    let mut itxt = b"XML:com.adobe.xmp\0".to_vec();
    itxt.extend_from_slice(&[1, 0, 0, 0]);
    itxt.extend_from_slice(zlib);
    let mut png = pixel[..iend].to_vec();
    png_chunk(&mut png, b"iTXt", &itxt);
    png.extend_from_slice(&pixel[iend..]);
    std::fs::write(path, png).unwrap();
}

/// Plan and execute a governed PNG export of a 512 x 512 synthetic frame
/// that carries the metadata of `source`.
fn carry(
    label: &str,
    root: &Path,
    governor: &MemoryGovernor,
    source: &Path,
    out: &Path,
) -> Result<(), EditError> {
    let (w, h) = (512, 512);
    let mut tiles = FnTileSource::new(w, h, move |x, y| synthetic_pixel(x, y, w, h));
    let target = ExportTarget {
        format: ExportFormat::Png,
        path: out,
        source_colour: &SourceColour::AssumedSrgb,
        metadata: MetadataPolicy::CarryFrom(source),
    };
    let plan = {
        let work = FloatWork {
            record: &STACK,
            source: &tiles,
            retained_bytes: 0,
            interactive: false,
            export: Some(target.shape()?),
            available_temporary_bytes: available_bytes(&root.join("tmp")),
        };
        plan_float_work(&work, governor)?
    };
    println!("{label}: plan {plan:?}");
    let result = execute_plan(&STACK, &plan, &mut tiles, SOURCE_ID, governor, Some(target));
    let snap = governor.snapshot();
    println!("{label}: governor after the job {snap:?}");
    assert!(snap.peak_bytes <= BUDGET, "{label}: peak over budget");
    assert!(
        snap.peak_bytes <= plan.peak_bytes,
        "{label}: the job leased more than its plan"
    );
    result.map(|_| ())
}

/// Increment 7 acceptance for carried metadata: a PNG whose compressed XMP
/// inflates past the whole budget is refused under the 1 GiB budget, with
/// every lease returned and the governed process's peak resident set at or
/// below the budget, and a valid 2 MiB compressed payload in the same process
/// is carried. Without a decompressed-size cap the export succeeds and the
/// process holds the inflated packet, and a copy of it, outside every lease.
#[test]
fn carried_metadata_bomb_stays_within_budget() {
    assert_parent();
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // The generator is checked on a small stream: it inflates to exactly the
    // spaces it promises, and its checksum is accepted.
    let mut small = Vec::new();
    flate2::read::ZlibDecoder::new(&spaces_zlib(3)[..])
        .read_to_end(&mut small)
        .unwrap();
    assert_eq!(small.len(), 3 << 20);
    assert!(small.iter().all(|&b| b == b' '));
    let work = WorkDir::new("metadata-bomb");
    run_governed(
        "metadata-bomb",
        "carried_metadata_bomb_governed_child",
        &work,
    );
}

/// Child process: the governed metadata-bomb run.
#[test]
fn carried_metadata_bomb_governed_child() {
    if std::env::var(ROLE).as_deref() != Ok("metadata-bomb-governed") {
        return;
    }
    let label = "metadata-bomb";
    let root = child_dir();
    let governor = MemoryGovernor::new(BUDGET).unwrap();

    let bomb = root.join("bomb.png");
    png_with_compressed_xmp(&bomb, &spaces_zlib(BOMB_INFLATED_MIB));
    println!(
        "{label}: source {} bytes, its XMP inflates to {} bytes, budget {BUDGET}",
        std::fs::metadata(&bomb).unwrap().len(),
        BOMB_INFLATED_MIB << 20
    );
    let bomb_out = root.join("bomb-out.png");
    match carry(label, &root, &governor, &bomb, &bomb_out) {
        Err(EditError::Export(message)) if message.contains("XMP") && message.contains("limit") => {
            println!("{label}: refused: {message}");
        }
        other => panic!("{label}: the compressed XMP bomb was not refused: {other:?}"),
    }
    assert!(!bomb_out.exists(), "{label}: a refused export left a file");
    assert_fully_settled(label, &governor);

    // A fresh governor, so this job's peak is measured on its own.
    let governor = MemoryGovernor::new(BUDGET).unwrap();
    let good = root.join("good.png");
    png_with_compressed_xmp(&good, &spaces_zlib(CARRIED_XMP_MIB));
    let good_out = root.join("good-out.png");
    carry(label, &root, &governor, &good, &good_out).unwrap();
    let written = std::fs::metadata(&good_out).unwrap().len();
    println!("{label}: carried a {CARRIED_XMP_MIB} MiB packet into {written} bytes");
    assert!(
        written > CARRIED_XMP_MIB << 20,
        "{label}: the packet was not carried"
    );
    assert_fully_settled(label, &governor);
    assert!(spill_entries(&root).is_empty());
    report_child_peak_rss();
}
