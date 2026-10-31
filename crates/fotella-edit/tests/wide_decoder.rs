//! Increment 10 acceptance: `wide_decoder_contract_preserves_depth_and_colour`.
//!
//! A 16-bit TIFF goes from a file on disk through the still decoder contract
//! (`decode_source_file_governed`), the contract's native-depth tile source,
//! and the version 2 executor (`plan_float_work`, `execute_plan`) to the
//! working frame the executor returns. The test fails if any stage narrows a
//! 16-bit sample to 8 bits, and if the declared input colour is dropped or
//! mislabelled on the way to the export's colour record.
//!
//! Depth: adjacent samples share their high byte and differ only in the low
//! byte (`0x2000` and `0x2041`, and so on), so an 8-bit narrowing anywhere
//! makes them equal. Each working value is held to an independent sRGB decode
//! of `sample / 65535` within 1e-6. At the darkest sample (`0x2000`) one
//! 16-bit step is about 2.9e-6 in linear light, so the tolerance is about a
//! third of a step, and an 8-bit step there (about 7.5e-4) is far outside it.
//!
//! Colour: a Display P3 file's primaries must arrive at the published
//! P3-to-Rec.709 matrix columns, negatives intact, and the same samples tagged
//! sRGB must not. The descriptor must name the exact embedded profile, and the
//! export's colour record must carry it.
//!
//! Fixtures are written by `fotella-image/tests/support/tiff.rs` from the
//! baseline TIFF tags, independent of the decoder under test.

#[path = "../../fotella-image/tests/support/tiff.rs"]
mod tiff;

use fotella_core::MemoryGovernor;
use fotella_edit::{
    execute_plan, plan_float_work, ExportTarget, FloatStack, FloatWork, Op, Output, StackRecord,
};
use fotella_export::{ExportFormat, MetadataPolicy, SourceSpace};
use fotella_image::{
    decode_source_file_governed, BuiltinProfile, DecodedSource, InputColour, LinearImage, Profile,
    SourceColour,
};
use tiff::Tiff;

const SOURCE_ID: u64 = 0xF07E_11A6_0000_0010;

/// Independent sRGB decode in f64 (IEC 61966-2-1), written here rather than
/// imported, so the reference shares no code with the conversion under test.
fn srgb_to_linear(sample: u16) -> f64 {
    let x = f64::from(sample) / 65535.0;
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

/// Linear Display P3 to linear Rec.709, rows by output channel: the published
/// matrix (both D65), to four decimals.
const P3_TO_709: [[f64; 3]; 3] = [
    [1.2249, -0.2247, 0.0],
    [-0.0420, 1.0419, 0.0],
    [-0.0197, -0.0786, 1.0979],
];

struct Scratch(std::path::PathBuf);

impl Scratch {
    fn new(label: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "fotella-inc10-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn assert_settled(label: &str, governor: &MemoryGovernor) {
    let s = governor.snapshot();
    assert_eq!(s.active_bytes, 0, "{label}: bytes outstanding");
    assert_eq!(s.active_leases, 0, "{label}: leases outstanding");
}

/// Run `source` through the version 2 executor with an empty stack and
/// return the working frame it produced.
fn execute(source: &DecodedSource, governor: &MemoryGovernor) -> LinearImage {
    let record = StackRecord::V2(FloatStack::from_ops(Vec::<Op>::new()).unwrap());
    let raster = source.raster().expect("a TIFF is an encoded raster");
    let mut tiles = raster.tile_source().unwrap();
    let work = FloatWork {
        record: &record,
        source: &tiles,
        retained_bytes: source.leased_bytes(),
        interactive: false,
        export: None,
        available_temporary_bytes: u64::MAX,
    };
    let plan = plan_float_work(&work, governor).unwrap();
    let done = execute_plan(&record, &plan, &mut tiles, SOURCE_ID, governor, None).unwrap();
    match done.output {
        Output::Image(leased) => leased.image().clone(),
        other => panic!("expected a contiguous frame, got {other:?}"),
    }
}

/// Export `source` through the executor and return the colour record the
/// export wrote.
fn export_record(
    source: &DecodedSource,
    governor: &MemoryGovernor,
    dir: &std::path::Path,
    name: &str,
) -> fotella_export::ColourRecord {
    let record = StackRecord::V2(FloatStack::from_ops(Vec::<Op>::new()).unwrap());
    let colour = source.metadata.colour.source_colour().unwrap().clone();
    let raster = source.raster().unwrap();
    let mut tiles = raster.tile_source().unwrap();
    let out = dir.join(format!("{name}.png"));
    let target = ExportTarget {
        format: ExportFormat::Png,
        path: &out,
        source_colour: &colour,
        metadata: MetadataPolicy::Strip(&out),
    };
    let work = FloatWork {
        record: &record,
        source: &tiles,
        retained_bytes: source.leased_bytes(),
        interactive: false,
        export: Some(target.shape().unwrap()),
        available_temporary_bytes: u64::MAX,
    };
    let plan = plan_float_work(&work, governor).unwrap();
    let done = execute_plan(
        &record,
        &plan,
        &mut tiles,
        SOURCE_ID,
        governor,
        Some(target),
    )
    .unwrap();
    match done.output {
        Output::Exported(record) => record,
        other => panic!("expected an export, got {other:?}"),
    }
}

#[test]
fn wide_decoder_contract_preserves_depth_and_colour() {
    let scratch = Scratch::new("acceptance");
    let governor = MemoryGovernor::new(64 << 20).unwrap();

    // ---- Depth: an untagged 16-bit RGB TIFF, 8 x 4. ----
    let (w, h) = (8u32, 4u32);
    let samples: Vec<u16> = (0..w * h * 3)
        .map(|i| 0x2000 + (i / 2) as u16 * 0x0200 + (i % 2) as u16 * 0x0041)
        .collect();
    let path = scratch.0.join("depth.tif");
    std::fs::write(&path, Tiff::rgb16(w, h, samples.clone()).encode()).unwrap();

    let source = decode_source_file_governed(&path, &governor).unwrap();
    assert_eq!(source.metadata.bits_per_sample, 16, "declared depth");
    assert_eq!(
        source.metadata.colour,
        InputColour::Raster(SourceColour::AssumedSrgb),
        "an untagged file is assumed sRGB and says so"
    );
    let executed = execute(&source, &governor);
    let (contiguous, lease) = source.raster().unwrap().to_working(&governor).unwrap();
    let mut worst = 0.0f64;
    let mut pairs = 0;
    for (label, image) in [("executor", &executed), ("to_working", &contiguous)] {
        assert_eq!((image.width(), image.height()), (w, h), "{label}");
        let got: Vec<f32> = image
            .pixels()
            .iter()
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect();
        for (i, (&g, &s)) in got.iter().zip(&samples).enumerate() {
            let want = srgb_to_linear(s);
            let err = (f64::from(g) - want).abs();
            worst = worst.max(err);
            assert!(
                err <= 1e-6,
                "{label}: sample {i} = {s:#06x} decoded to {g}, expected {want} (an 8-bit path gives {})",
                srgb_to_linear((s >> 8) * 257)
            );
        }
        for i in (0..got.len()).step_by(2) {
            assert_eq!(
                samples[i] >> 8,
                samples[i + 1] >> 8,
                "fixture pairs share a high byte"
            );
            assert!(
                got[i + 1] > got[i],
                "{label}: samples {:#06x} and {:#06x} collapsed to {} and {}: narrowed to 8 bits",
                samples[i],
                samples[i + 1],
                got[i],
                got[i + 1]
            );
            pairs += 1;
        }
    }
    println!(
        "depth: {} samples through the executor and to_working, worst error {worst:.3e} against the 16-bit reference; {pairs} same-high-byte pairs kept apart",
        samples.len()
    );
    drop((executed, contiguous, lease, source));
    assert_settled("depth", &governor);

    // ---- Colour: the same 16-bit samples tagged Display P3, then sRGB. ----
    let patches: [[u16; 3]; 6] = [
        [65535, 0, 0],
        [0, 65535, 0],
        [0, 0, 65535],
        [0x8000, 0x8000, 0x8000],
        [0x8080, 0x8080, 0x8080],
        [0x8000, 0, 0],
    ];
    let flat: Vec<u16> = patches.iter().flatten().copied().collect();
    let mut tagged_values = Vec::new();
    for which in [BuiltinProfile::DisplayP3, BuiltinProfile::Srgb] {
        let profile = Profile::builtin(which);
        let path = scratch.0.join(format!("{which:?}.tif"));
        let bytes = Tiff {
            icc: Some(profile.icc_bytes().to_vec()),
            ..Tiff::rgb16(6, 1, flat.clone())
        }
        .encode();
        std::fs::write(&path, bytes).unwrap();
        let source = decode_source_file_governed(&path, &governor).unwrap();
        assert_eq!(
            source.metadata.bits_per_sample, 16,
            "{which:?}: declared depth"
        );
        assert_eq!(
            source.metadata.colour,
            InputColour::Raster(SourceColour::Embedded(profile.info().clone())),
            "{which:?}: the descriptor must name the embedded profile"
        );
        let image = execute(&source, &governor);
        let px = image.pixels();

        // Primaries: through the profile's own matrix, negatives intact.
        for (k, patch) in patches[..3].iter().enumerate() {
            let enc = patch.map(srgb_to_linear);
            let want: [f64; 3] = match which {
                BuiltinProfile::DisplayP3 => {
                    P3_TO_709.map(|row| row.iter().zip(&enc).map(|(m, c)| m * c).sum::<f64>())
                }
                _ => enc,
            };
            for c in 0..3 {
                let got = f64::from(px[k][c]);
                assert!(
                    (got - want[c]).abs() <= 2e-3,
                    "{which:?} patch {k} channel {c}: got {got}, expected {:.4} (all three: {:?})",
                    want[c],
                    &px[k][..3]
                );
            }
        }

        // Depth inside the tagged path: 0x8000 and 0x8080 greys must stay
        // apart by the 16-bit difference.
        let want_step = srgb_to_linear(0x8080) - srgb_to_linear(0x8000);
        let got_step = f64::from(px[4][1]) - f64::from(px[3][1]);
        assert!(
            (got_step - want_step).abs() <= want_step * 0.05,
            "{which:?}: grey step {got_step}, expected {want_step}: narrowed or misconverted"
        );

        let record = export_record(&source, &governor, &scratch.0, &format!("{which:?}-export"));
        assert_eq!(
            record.input_profile.as_ref(),
            Some(profile.info()),
            "{which:?}: the export's colour record must carry the declared profile"
        );
        assert_eq!(record.source_space, SourceSpace::Measured, "{which:?}");
        tagged_values.push(px[0]);
        drop((image, source));
        assert_settled(&format!("{which:?}"), &governor);
    }
    // The two tags give different working colours for the same samples:
    // a mislabelled file cannot pass both arms above.
    assert!(
        (tagged_values[0][0] - tagged_values[1][0]).abs() > 0.2,
        "P3 red {:?} against sRGB red {:?}",
        tagged_values[0],
        tagged_values[1]
    );
    println!(
        "colour: Display P3 red -> {:?}, sRGB red -> {:?}",
        &tagged_values[0][..3],
        &tagged_values[1][..3]
    );
}
