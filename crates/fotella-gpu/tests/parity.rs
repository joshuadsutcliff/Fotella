//! GPU kernels against their CPU references.
//!
//! The CPU kernels are canonical. A GPU kernel is accepted for preview when,
//! on the fixture frame, its float output encodes to sRGB8 within one code
//! value of the CPU kernel's (increment 8's fixture tolerance) on every
//! channel; the float difference is printed beside it. The display lookup
//! table is held to the same tolerance against the CPU display transform on
//! increment 8's four fixture profiles. These are kernel tests: none of them
//! arms the display table, and none builds a managed verdict. The fixture
//! targets are `DisplayTransform::for_profile`, which reports as a transform
//! to a profile and which the table refuses to arm. Repeated runs on the one
//! device are compared bit for bit.
//!
//! On macOS a missing adapter is a failure, not a skip. Elsewhere the test
//! prints the adapter's absence, which is the reason the executor reports.

use fotella_core::{MemoryGovernor, MemoryKind};
use fotella_gpu::display_lut::{
    validation_patches, worst_codes, ArmedDisplayLut, LutTables, LUT_TOLERANCE_CODES,
};
use fotella_gpu::GpuContext;
use fotella_image::accel::{PixelAccelerator, PixelKernel};
use fotella_image::display::DisplayTransform;
use fotella_image::{BuiltinProfile, LinearImage, MatrixShaper, Profile, RawCurve};

fn gpu() -> Option<GpuContext> {
    match GpuContext::new() {
        Ok(g) => Some(g),
        Err(e) if cfg!(target_os = "macos") => {
            panic!("{e}: macOS has Metal, so this is a failure, not a skip")
        }
        Err(e) => {
            println!("no GPU on this machine: {e}");
            None
        }
    }
}

/// A deterministic frame: values from -0.2 to 4, a few near zero, and the
/// extremes the CPU kernels saturate.
fn fixture(width: u32, height: u32) -> LinearImage {
    let mut state = 0x2545_f491_4f6c_dd1du64;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 40) as f32 / (1u64 << 24) as f32
    };
    let mut px: Vec<[f32; 4]> = (0..width * height)
        .map(|_| {
            [
                next() * 4.2 - 0.2,
                next() * 1.2,
                next() * next(),
                0.25 + next() * 0.75,
            ]
        })
        .collect();
    px[0] = [3.0e38, 3.0e38, 3.0e38, 1.0];
    px[1] = [-3.0e38, 1.0, 0.5, 1.0];
    px[2] = [0.0, 0.0, 0.0, 0.0];
    px[3] = [1.0e-30, 2.0e-30, -1.0e-30, 1.0];
    LinearImage::from_linear_rgba(width, height, px).unwrap()
}

fn encode(image: &LinearImage) -> Vec<u8> {
    image.to_srgb8()
}

const KERNELS: [PixelKernel; 10] = [
    PixelKernel::Exposure { stops: 1.5 },
    PixelKernel::Exposure { stops: -3.25 },
    PixelKernel::Contrast { mult: 1.6 },
    PixelKernel::Contrast { mult: 0.0 },
    PixelKernel::WhiteBalance { shift: 70.0 },
    PixelKernel::WhiteBalance { shift: -100.0 },
    PixelKernel::Saturation { mult: 1.8 },
    PixelKernel::Saturation { mult: 0.0 },
    PixelKernel::Levels {
        black: 0.05,
        white: 0.9,
    },
    PixelKernel::Levels {
        black: -0.1,
        white: 2.0,
    },
];

#[test]
fn pixel_kernels_match_the_cpu_reference() {
    let Some(gpu) = gpu() else { return };
    println!("adapter: {}", gpu.adapter());
    let source = fixture(613, 409);
    let n = source.pixels().len();
    let mut chain = Vec::new();
    for k in KERNELS {
        let governor = MemoryGovernor::new(u64::MAX / 2).unwrap();
        let mut cpu = source.clone();
        k.apply_cpu(&mut cpu).unwrap();
        let mut gpu_out = source.clone();
        let run = gpu.run(&mut gpu_out, &[k], &governor).unwrap();
        let mut worst_rel = 0f32;
        let mut exact = 0usize;
        for ((a, b), s) in cpu
            .pixels()
            .iter()
            .zip(gpu_out.pixels())
            .zip(source.pixels())
        {
            assert_eq!(
                a[3].to_bits(),
                b[3].to_bits(),
                "{k:?}: alpha is bit-identical"
            );
            if a == b {
                exact += 1;
            }
            for c in 0..3 {
                // Scaled by the larger of the result, the input and one: an
                // absolute difference for values up to one, relative above.
                // A result near zero (contrast near its pivot) is a
                // difference of large terms, so its own size is no scale.
                let scale = a[c].abs().max(s[c].abs()).max(1.0);
                worst_rel = worst_rel.max((a[c] - b[c]).abs() / scale);
            }
        }
        let codes = worst_codes(&encode(&cpu), &encode(&gpu_out));
        println!(
            "{:<13} {k:?}: worst {codes} codes after sRGB8, worst scaled float difference {worst_rel:.3e}, \
             {exact} of {n} pixels bit-identical; GPU requested {} bytes, padding estimate {}",
            k.name(),
            run.requested_bytes,
            run.padding_estimate_bytes
        );
        assert!(codes <= 1, "{k:?}: {codes} codes from the CPU reference");
        assert!(worst_rel < 1.0e-5, "{k:?}: scaled difference {worst_rel}");
        assert_eq!(
            run.requested_bytes,
            3 * n as u64 * 16 + 256,
            "{k:?}: exact requested bytes"
        );
        assert!(
            governor.snapshot().is_settled(),
            "{k:?}: GPU leases returned"
        );
        chain.push(k);
    }
    // The whole chain in one run: one upload, ten dispatches, one readback.
    let governor = MemoryGovernor::new(u64::MAX / 2).unwrap();
    let mut cpu = source.clone();
    for k in &chain {
        k.apply_cpu(&mut cpu).unwrap();
    }
    let mut gpu_out = source.clone();
    let _ = gpu.take_dispatches();
    let run = gpu.run(&mut gpu_out, &chain, &governor).unwrap();
    let log = gpu.take_dispatches();
    let codes = worst_codes(&encode(&cpu), &encode(&gpu_out));
    println!(
        "chain of {}: worst {codes} codes, {} dispatches logged",
        chain.len(),
        log.len()
    );
    assert!(codes <= 1);
    assert_eq!(run.dispatches as usize, chain.len());
    assert_eq!(
        log.iter().map(|d| d.kernel).collect::<Vec<_>>(),
        chain.iter().map(PixelKernel::name).collect::<Vec<_>>()
    );
}

#[test]
fn a_short_budget_refuses_the_gpu_run_and_leaves_the_frame() {
    let Some(gpu) = gpu() else { return };
    let source = fixture(64, 32);
    let need = gpu.lease_bytes(64, 32, 1).unwrap();
    let governor = MemoryGovernor::new(need - 1).unwrap();
    let mut image = source.clone();
    let _ = gpu.take_dispatches();
    let err = gpu
        .run(
            &mut image,
            &[PixelKernel::Exposure { stops: 1.0 }],
            &governor,
        )
        .unwrap_err();
    println!("refused: {err}");
    assert!(err.starts_with("GPU buffers: "), "{err}");
    assert_eq!(image, source, "a refused run leaves the frame");
    assert!(gpu.take_dispatches().is_empty(), "nothing was dispatched");
    assert!(governor.snapshot().is_settled());
    assert_eq!(governor.active_bytes_for(MemoryKind::Gpu), 0);
}

/// Adobe RGB (1998) colorants with gamma 2.2, as increment 8's fixture.
#[test]
fn padding_alone_refuses_a_gpu_run_whose_requested_bytes_fit() {
    let Some(gpu) = gpu() else { return };
    let source = fixture(96, 96);
    // Upload, storage and readback frames and one parameter block: the
    // requested bytes exactly, so only the charged padding can refuse.
    let requested = 3 * 96 * 96 * 16 + 256;
    let charged = gpu.lease_bytes(96, 96, 1).unwrap();
    assert!(
        charged > requested,
        "the lease charges padding over {requested} requested bytes"
    );
    let governor = MemoryGovernor::new(requested).unwrap();
    assert_eq!(
        governor.try_acquire(MemoryKind::Gpu, charged).unwrap_err(),
        fotella_core::MemoryError::BudgetExceeded {
            requested_bytes: charged,
            active_bytes: 0,
            budget_bytes: requested,
        },
        "the governor's typed refusal names the charged and budgeted bytes"
    );
    let mut image = source.clone();
    let _ = gpu.take_dispatches();
    let err = gpu
        .run(
            &mut image,
            &[PixelKernel::Exposure { stops: 1.0 }],
            &governor,
        )
        .unwrap_err();
    println!("refused: {err}");
    assert!(err.starts_with("GPU buffers: "), "{err}");
    assert!(
        err.contains(&format!("request of {charged} bytes")),
        "{err}"
    );
    assert_eq!(image, source, "a refused run leaves the frame");
    assert!(gpu.take_dispatches().is_empty(), "nothing was dispatched");
    assert!(governor.snapshot().is_settled());
}

/// The display lookup table's real path, as `ArmedDisplayLut::encode` calls
/// it: the governor sees the encoded frame's CPU lease and one GPU lease of
/// requested bytes plus the charged padding and object allowance, together
/// at the peak, and a budget that fits the requested bytes but not the
/// charge refuses the run before anything is dispatched.
#[test]
fn the_display_lut_leases_its_charge_on_the_real_path() {
    let Some(gpu) = gpu() else { return };
    let image = fixture(96, 96);
    let tables = LutTables::sample(&DisplayTransform::srgb_fallback(
        "lease test: the sRGB fallback target",
    ))
    .unwrap();
    let governor = MemoryGovernor::new(u64::MAX / 2).unwrap();
    let lut = gpu.evaluate_lut(&tables, &image, &governor).unwrap();
    let frame = lut.rgba.len() as u64;
    let requested = lut.requested_gpu_bytes;
    let gpu_leased = requested + lut.padding_estimate_bytes;
    println!(
        "display lut 96 x 96: frame {frame}, GPU requested {}, padding and objects {}, peak {}",
        lut.requested_gpu_bytes,
        lut.padding_estimate_bytes,
        governor.snapshot().peak_bytes
    );
    assert_eq!(frame, 96 * 96 * 4);
    assert!(
        lut.padding_estimate_bytes > 0,
        "the run is charged padding over its requested bytes"
    );
    assert_eq!(
        governor.snapshot().peak_bytes,
        frame + gpu_leased,
        "the frame's lease and the GPU lease of requested bytes plus the charge were held together"
    );
    assert_eq!(
        governor.active_bytes_for(MemoryKind::Gpu),
        0,
        "the GPU lease was returned"
    );
    drop(lut);
    assert!(governor.snapshot().is_settled());

    // Room for the frame and the requested GPU bytes, not the charge.
    let governor = MemoryGovernor::new(frame + requested).unwrap();
    let _ = gpu.take_dispatches();
    let err = gpu.evaluate_lut(&tables, &image, &governor).unwrap_err();
    println!("refused: {err}");
    assert!(err.starts_with("GPU buffers: "), "{err}");
    assert!(
        err.contains(&format!("request of {gpu_leased} bytes")),
        "{err}"
    );
    assert!(gpu.take_dispatches().is_empty(), "nothing was dispatched");
    assert!(governor.snapshot().is_settled());
}

fn wide_gamma_profile() -> Profile {
    Profile::from_matrix_shaper(
        "Fixture wide gamut gamma 2.2",
        &MatrixShaper {
            colorants: [
                [0.609_741, 0.311_111, 0.019_470],
                [0.205_276, 0.625_671, 0.060_867],
                [0.149_185, 0.063_217, 0.744_663],
            ],
            curves: std::array::from_fn(|_| RawCurve::Parametric(vec![2.199_218_8])),
        },
    )
    .unwrap()
}

/// sRGB colorants with a 1024-entry Rec. 709 curve, as increment 8's fixture.
fn sampled_curve_profile() -> Profile {
    let rec709 = |v: f64| {
        if v < 0.081 {
            v / 4.5
        } else {
            ((v + 0.099) / 1.099).powf(1.0 / 0.45)
        }
    };
    let table: Vec<u16> = (0..1024)
        .map(|i| (rec709(f64::from(i) / 1023.0) * 65535.0).round() as u16)
        .collect();
    let srgb = Profile::builtin(BuiltinProfile::Srgb)
        .matrix_shaper()
        .unwrap();
    Profile::from_matrix_shaper(
        "Fixture sampled Rec. 709 curve",
        &MatrixShaper {
            colorants: srgb.colorants,
            curves: std::array::from_fn(|_| RawCurve::Sampled(table.clone())),
        },
    )
    .unwrap()
}

/// Every 8-bit grey, a sweep of every 17th code on each axis decoded to
/// linear, and the validation patches.
fn lut_sweep() -> LinearImage {
    let decode = |c: u8| {
        let x = f64::from(c) / 255.0;
        (if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }) as f32
    };
    let mut px: Vec<[f32; 4]> = (0..=255u8)
        .map(|c| [decode(c), decode(c), decode(c), 1.0])
        .collect();
    for r in (0..=255u8).step_by(17) {
        for g in (0..=255u8).step_by(17) {
            for b in (0..=255u8).step_by(17) {
                px.push([decode(r), decode(g), decode(b), 1.0]);
            }
        }
    }
    px.extend_from_slice(validation_patches().pixels());
    let n = px.len() as u32;
    LinearImage::from_linear_rgba(n, 1, px).unwrap()
}

#[test]
fn display_lut_tables_match_the_cpu_transform() {
    let Some(gpu) = gpu() else { return };
    let sweep = lut_sweep();
    let fallback = DisplayTransform::srgb_fallback("parity test: the sRGB fallback target");
    let fixtures = [
        (
            "fixture Display P3",
            Profile::builtin(BuiltinProfile::DisplayP3).clone(),
        ),
        ("fixture wide gamma 2.2", wide_gamma_profile()),
        ("fixture sampled Rec. 709 curve", sampled_curve_profile()),
    ];
    let mut transforms = vec![("sRGB fallback target", fallback)];
    for (label, profile) in fixtures {
        transforms.push((label, DisplayTransform::for_profile(profile).unwrap()));
    }
    for (label, transform) in &transforms {
        let governor = MemoryGovernor::new(u64::MAX / 2).unwrap();
        let tables = LutTables::sample(transform).unwrap();
        let cpu = transform.encode(&governor, &sweep).unwrap();
        let lut = gpu.evaluate_lut(&tables, &sweep, &governor).unwrap();
        let worst = worst_codes(cpu.rgba(), &lut.rgba);
        let off = cpu
            .rgba()
            .iter()
            .zip(&lut.rgba)
            .filter(|(a, b)| a != b)
            .count();
        println!(
            "{label}: {} pixels, worst {worst} codes, {off} of {} channels differ; GPU requested {} bytes, \
             padding estimate {}",
            sweep.pixels().len(),
            cpu.rgba().len(),
            lut.requested_gpu_bytes,
            lut.padding_estimate_bytes
        );
        assert!(worst <= LUT_TOLERANCE_CODES, "{label}: {worst} codes");
        drop((cpu, lut));
        assert!(governor.snapshot().is_settled(), "{label}: leases returned");
    }
}

#[test]
fn the_display_lut_refuses_an_srgb_fallback_with_its_reason() {
    let Some(gpu) = gpu() else { return };
    let reason =
        "macOS: the compositor step is unmeasured: the layer declares no colour match (fixture)";
    let fallback = DisplayTransform::srgb_fallback(reason);
    let governor = MemoryGovernor::new(u64::MAX / 2).unwrap();
    let _ = gpu.take_dispatches();
    let refused = ArmedDisplayLut::arm(&fallback, &gpu, &governor).unwrap_err();
    assert_eq!(
        refused, reason,
        "the refusal is the verdict's reason, verbatim"
    );
    assert!(
        gpu.take_dispatches().is_empty(),
        "a refused arm dispatches nothing"
    );
    assert!(governor.snapshot().is_settled());
}

/// A transform built for a fixture profile has no display verdict, so the
/// table refuses it the same way: nothing sampled, leased or dispatched.
#[test]
fn the_display_lut_refuses_a_profile_transform() {
    let Some(gpu) = gpu() else { return };
    let fixture =
        DisplayTransform::for_profile(Profile::builtin(BuiltinProfile::DisplayP3).clone()).unwrap();
    let governor = MemoryGovernor::new(u64::MAX / 2).unwrap();
    let _ = gpu.take_dispatches();
    let refused = ArmedDisplayLut::arm(&fixture, &gpu, &governor).unwrap_err();
    assert_eq!(
        refused,
        fotella_image::display::PROFILE_TRANSFORM_IS_NOT_A_DISPLAY
    );
    assert!(gpu.take_dispatches().is_empty());
    assert!(governor.snapshot().is_settled());
}

/// Same device, same driver, same input: the same bits. Each pixel kernel,
/// the ten-kernel chain and the lookup table on every fixture target run
/// three times from the same source in one process, and every float of runs
/// two and three must equal run one's bit for bit (LUT output byte for
/// byte). This is the evidence for the `gpu_determinism` declaration's
/// same-device reading; it says nothing about another device or driver.
#[test]
fn gpu_runs_repeat_bit_for_bit_on_one_device() {
    let Some(gpu) = gpu() else { return };
    println!("adapter: {}", gpu.adapter());
    let source = fixture(613, 409);
    let bits = |image: &LinearImage| -> Vec<u32> {
        image
            .pixels()
            .iter()
            .flat_map(|p| p.map(f32::to_bits))
            .collect()
    };
    let run = |kernels: &[PixelKernel]| -> Vec<u32> {
        let governor = MemoryGovernor::new(u64::MAX / 2).unwrap();
        let mut out = source.clone();
        gpu.run(&mut out, kernels, &governor).unwrap();
        bits(&out)
    };
    let mut cases: Vec<(String, Vec<PixelKernel>)> = KERNELS
        .iter()
        .map(|k| (format!("{k:?}"), vec![*k]))
        .collect();
    cases.push(("chain of 10".into(), KERNELS.to_vec()));
    for (label, kernels) in &cases {
        let first = run(kernels);
        for repeat in 2..=3 {
            let again = run(kernels);
            let differ = first.iter().zip(&again).filter(|(a, b)| a != b).count();
            assert_eq!(
                differ,
                0,
                "{label}: run {repeat} differs from run 1 in {differ} of {} floats",
                first.len()
            );
        }
        println!(
            "{label}: 3 runs, {} floats each, bit-identical",
            first.len()
        );
    }

    let sweep = lut_sweep();
    for (label, transform) in [
        (
            "sRGB fallback target",
            DisplayTransform::srgb_fallback("determinism test"),
        ),
        (
            "fixture Display P3",
            DisplayTransform::for_profile(Profile::builtin(BuiltinProfile::DisplayP3).clone())
                .unwrap(),
        ),
        (
            "fixture wide gamma 2.2",
            DisplayTransform::for_profile(wide_gamma_profile()).unwrap(),
        ),
        (
            "fixture sampled Rec. 709 curve",
            DisplayTransform::for_profile(sampled_curve_profile()).unwrap(),
        ),
    ] {
        let tables = LutTables::sample(&transform).unwrap();
        let governor = MemoryGovernor::new(u64::MAX / 2).unwrap();
        let first = gpu
            .evaluate_lut(&tables, &sweep, &governor)
            .unwrap()
            .rgba
            .clone();
        for repeat in 2..=3 {
            let again = gpu.evaluate_lut(&tables, &sweep, &governor).unwrap();
            assert_eq!(
                first, again.rgba,
                "{label}: LUT run {repeat} differs from run 1"
            );
        }
        println!("{label}: 3 LUT runs, {} bytes each, identical", first.len());
    }
}
