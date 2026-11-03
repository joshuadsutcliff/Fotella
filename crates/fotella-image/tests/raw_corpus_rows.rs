//! Per-body CR3 rows against the hosted RAW corpus. Each row names one Canon
//! CR3 body and its exact manifest path in `ci/raw-corpus/manifest.json`. The
//! rows exercise the `fotella-raw-worker` executable's plain `decode` subcommand
//! and not the app's admission, which refuses CR3 today. They need
//! `FOTELLA_RAW_CORPUS`, so they stay ignored in the default suite.

use std::path::PathBuf;

use fotella_image::raw::wire::read_frame;
use fotella_image::raw::RawPixels;

const WORKER: &str = env!("CARGO_BIN_EXE_fotella-raw-worker");
const CORPUS_VAR: &str = "FOTELLA_RAW_CORPUS";
const MAX_SAMPLES: u64 = 2_000_000_000;

/// Temp directory for the worker's output, removed on drop so every path cleans up.
struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn check_body(body: &str, manifest_path: &str, metadata_model: &str) {
    let corpus = std::env::var_os(CORPUS_VAR)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            panic!("{body}: {CORPUS_VAR} is not set; this row needs the hosted RAW corpus")
        });
    let file = corpus.join(manifest_path);
    assert!(
        file.is_file(),
        "{body}: corpus file {} is missing",
        file.display()
    );
    let dir = TempDir(std::env::temp_dir().join(format!(
        "fotella-raw-corpus-row-{}-{}",
        std::process::id(),
        body.replace(' ', "-")
    )));
    std::fs::create_dir_all(&dir.0).unwrap();
    let out = dir.0.join("frame.out");
    let status = std::process::Command::new(WORKER)
        .arg("decode")
        .arg(&file)
        .arg(&out)
        .arg(MAX_SAMPLES.to_string())
        .status()
        .unwrap_or_else(|error| panic!("{body}: the worker did not start: {error}"));
    assert!(
        status.success(),
        "{body}: {manifest_path} did not decode: {status:?}"
    );
    let mut output = std::fs::File::open(&out)
        .unwrap_or_else(|error| panic!("{body}: the worker wrote no frame: {error}"));
    let frame = read_frame(&mut output, MAX_SAMPLES)
        .unwrap_or_else(|error| panic!("{body}: the frame did not read back: {error}"));
    assert!(
        frame.width > 0 && frame.height > 0,
        "{body}: empty frame {}x{}",
        frame.width,
        frame.height
    );
    let samples = match &frame.pixels {
        RawPixels::U16(values) => values.len(),
        RawPixels::F32(values) => values.len(),
    };
    assert!(samples > 0, "{body}: the frame has no pixels");
    assert_eq!(
        frame.model, metadata_model,
        "{body}: the file's metadata reports another model"
    );
}

macro_rules! cr3_body_rows {
    ($($name:ident, $body:literal, $path:literal, $model:literal;)*) => {
        $(
            #[test]
            #[ignore = "needs FOTELLA_RAW_CORPUS; run with --include-ignored"]
            fn $name() {
                check_body($body, $path, $model);
            }
        )*
    };
}

cr3_body_rows! {
    cr3_body_canon_eos_250d, "Canon EOS 250D", "cc0/canon-eos-250d-3387.cr3", "Canon EOS 250D";
    cr3_body_canon_eos_90d, "Canon EOS 90D", "cc0/canon-eos-90d-4650.cr3", "Canon EOS 90D";
    cr3_body_canon_eos_m50, "Canon EOS M50", "cc0/canon-eos-m50-4656.cr3", "Canon EOS M50";
    cr3_body_canon_eos_m6_mark_ii, "Canon EOS M6 Mark II", "cc0/canon-eos-m6-mark-ii-3714.cr3", "Canon EOS M6 Mark II";
    cr3_body_canon_eos_r, "Canon EOS R", "cc0/canon-eos-r-4543.cr3", "Canon EOS R";
    cr3_body_canon_eos_r10, "Canon EOS R10", "cc0/canon-eos-r10-5907.cr3", "Canon EOS R10";
    cr3_body_canon_eos_r100, "Canon EOS R100", "cc0/canon-eos-r100-7897.cr3", "Canon EOS R100";
    cr3_body_canon_eos_r5, "Canon EOS R5", "cc0/canon-eos-r5-4692.cr3", "Canon EOS R5";
    cr3_body_canon_eos_r5_mark_ii, "Canon EOS R5 Mark II", "cc0/canon-eos-r5-mark-ii-7884.cr3", "Canon EOS R5m2";
    cr3_body_canon_eos_r50, "Canon EOS R50", "cc0/canon-eos-r50-6646.cr3", "Canon EOS R50";
    cr3_body_canon_eos_r6, "Canon EOS R6", "cc0/canon-eos-r6-4660.cr3", "Canon EOS R6";
    cr3_body_canon_eos_r6_mark_ii, "Canon EOS R6 Mark II", "cc0/canon-eos-r6-mark-ii-6403.cr3", "Canon EOS R6m2";
    cr3_body_canon_eos_r7, "Canon EOS R7", "cc0/canon-eos-r7-5635.cr3", "Canon EOS R7";
    cr3_body_canon_eos_r8, "Canon EOS R8", "cc0/canon-eos-r8-6587.cr3", "Canon EOS R8";
    cr3_body_canon_eos_rebel_sl3, "Canon EOS Rebel SL3", "cc0/canon-eos-rebel-sl3-3738.cr3", "Canon EOS Rebel SL3";
    cr3_body_canon_eos_rp, "Canon EOS RP", "cc0/canon-eos-rp-4672.cr3", "Canon EOS RP";
}
