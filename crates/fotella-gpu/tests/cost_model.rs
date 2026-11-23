//! Measures the figures behind `fotella_gpu::MEASURED_COST_MODEL` and checks
//! the shipped model predicts the measured winner at the sizes it was fitted
//! on. Run it in release for figures worth recording:
//! `cargo test --release -p fotella-gpu --test cost_model -- --nocapture`.
//! A debug build prints debug-build figures and only checks they are finite
//! and positive. Software and paravirtual adapters are skipped.

use std::time::Instant;

use fotella_core::platform_capability::{AdapterClass, CapabilityStatus};
use fotella_core::MemoryGovernor;
use fotella_gpu::GpuContext;
use fotella_image::accel::{PixelAccelerator, PixelKernel};
use fotella_image::LinearImage;

fn frame(edge: u32) -> LinearImage {
    let px = (0..edge * edge)
        .map(|i| {
            let v = (i % 997) as f32 / 997.0;
            [v, 1.0 - v, v * 0.5, 1.0]
        })
        .collect();
    LinearImage::from_linear_rgba(edge, edge, px).unwrap()
}

fn chain(k: usize) -> Vec<PixelKernel> {
    (0..k)
        .map(|i| match i % 3 {
            0 => PixelKernel::Exposure { stops: 0.25 },
            1 => PixelKernel::Saturation { mult: 1.1 },
            _ => PixelKernel::Contrast { mult: 1.05 },
        })
        .collect()
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.total_cmp(b));
    v[v.len() / 2]
}

fn cpu_ns(image: &LinearImage, k: usize) -> f64 {
    median(
        (0..5)
            .map(|_| {
                let mut img = image.clone();
                let t = Instant::now();
                for kernel in chain(k) {
                    kernel.apply_cpu(&mut img).unwrap();
                }
                t.elapsed().as_nanos() as f64
            })
            .collect(),
    )
}

fn gpu_ns(gpu: &GpuContext, image: &LinearImage, k: usize) -> f64 {
    let governor = MemoryGovernor::new(u64::MAX / 2).unwrap();
    let kernels = chain(k);
    median(
        (0..5)
            .map(|_| {
                let mut img = image.clone();
                let t = Instant::now();
                gpu.run(&mut img, &kernels, &governor).unwrap();
                t.elapsed().as_nanos() as f64
            })
            .collect(),
    )
}

#[test]
fn measure_cost_model() {
    // The hosted Windows runner's adapter fails wgpu buffer validation
    // ("Buffer with 'fotella upload' label is invalid", run 45118022564). The
    // cost model is measured on hardware; macOS CI and the LAN hosts still run it.
    if cfg!(windows) && std::env::var_os("GITHUB_ACTIONS").is_some_and(|v| v == "true") {
        return println!("skipped: hosted Windows CI runner (GITHUB_ACTIONS=true)");
    }
    let gpu = match GpuContext::new() {
        Ok(g) => g,
        Err(e) if cfg!(target_os = "macos") => panic!("{e}: a failure on macOS, not a skip"),
        Err(e) => return println!("no GPU: {e}"),
    };
    // A software or paravirtual adapter can stall this sweep for tens of
    // minutes (Microsoft Basic Render Driver, about 50), so skip it. [claude-code 2026-11-01]
    if let CapabilityStatus::Available(adapter) = fotella_gpu::probe_adapter().status {
        if adapter.class != AdapterClass::Hardware {
            return println!(
                "skipping: adapter {} is class {}; the cost model is measured on hardware adapters only, \
                 so a software or paravirtual adapter is skipped",
                adapter.name,
                adapter.class.key()
            );
        }
    }
    let _ = gpu.take_dispatches();
    let tiny = frame(16);
    let big = frame(2048);
    let n = f64::from(2048u32 * 2048);
    let _warm = gpu_ns(&gpu, &tiny, 1);
    let fixed = gpu_ns(&gpu, &tiny, 1);
    let big1 = gpu_ns(&gpu, &big, 1);
    let big8 = gpu_ns(&gpu, &big, 8);
    let gpu_px = ((big8 - big1) / (7.0 * n)).max(0.0);
    let transfer = ((big1 - fixed - n * gpu_px) / (2.0 * 16.0 * n)).max(0.0);
    let cpu_px = (cpu_ns(&big, 8) - cpu_ns(&big, 1)) / (7.0 * n);
    println!(
        "{}: cpu_ns_per_pixel_kernel {cpu_px:.4}, gpu_fixed_ns {fixed:.0}, transfer_ns_per_byte {transfer:.5}, \
         gpu_ns_per_pixel_kernel {gpu_px:.5} ({})",
        gpu.adapter(),
        if cfg!(debug_assertions) { "debug build" } else { "release build" }
    );
    for x in [cpu_px, fixed, transfer] {
        assert!(x.is_finite() && x > 0.0, "{x}");
    }
    let model = fotella_gpu::MEASURED_COST_MODEL;
    for (edge, k) in [
        (256u32, 1usize),
        (256, 4),
        (1024, 1),
        (1024, 4),
        (2048, 1),
        (2048, 8),
    ] {
        let image = frame(edge);
        let measured = (cpu_ns(&image, k), gpu_ns(&gpu, &image, k));
        let p = model.predict(u64::from(edge) * u64::from(edge), k);
        println!(
            "{edge} x {edge}, {k} kernels: measured CPU {:.2} ms GPU {:.2} ms; model {}",
            measured.0 / 1e6,
            measured.1 / 1e6,
            p.words()
        );
        if !cfg!(debug_assertions) {
            assert_eq!(
                p.gpu_wins(),
                measured.1 < measured.0,
                "{edge} x {edge}, {k} kernels: the model names the other winner"
            );
        }
    }
}
