//! Increment 9 acceptance: `backend_report_matches_executed_nodes`.
//!
//! A version 2 job runs through the governed executor with a real GPU
//! accelerator, its preview goes through the display hand-off, and the
//! backend report is the record those two executors appended. The test holds
//! the report against evidence the recorder does not write:
//!
//! - The GPU dispatch log. `fotella_gpu::GpuContext` appends one entry per
//!   kernel dispatch after the submission that carried it. The kernels the
//!   report names as GPU must be exactly the kernels the device dispatched,
//!   in order, and a CPU row must have no dispatch. A row that says GPU for a
//!   node the CPU ran, or CPU for a node the GPU ran, fails here.
//! - The requested backend. A row that ran on the CPU under a GPU or
//!   Automatic request must carry a non-empty reason.
//! - Increment 8's display verdict. The live verdict here is the production
//!   one: a nil-colour-space `BGRA8Unorm` declaration with the shipped,
//!   empty compositor observation table, which is an sRGB fallback. The
//!   display node must name the sRGB fallback, its reason must be the
//!   transform's fallback reason verbatim, its row must equal increment 8's
//!   `Display transform:` row, and the GPU lookup table must have refused,
//!   with no `display_lut` dispatch.
//!
//! On macOS a missing GPU adapter is a failure, not a skip. Elsewhere the
//! jobs run with the adapter's absence as the reason, and the same checks
//! apply to an all-CPU report.

use std::sync::Arc;

use fotella_core::backend::{BackendRecord, NodeStage, Ran};
use fotella_core::{ComputeBackend, MemoryGovernor};
use fotella_edit::{
    execute_plan_with, plan_float_work, Backends, ExportTarget, FloatStack, FloatWork, Levels, Op,
    Output, Rotate, StackRecord,
};
use fotella_gpu::{Dispatch, GpuContext};
use fotella_image::accel::PixelAccelerator;
use fotella_image::tiled::Srgb8TileSource;
use fotella_ui::display::{DisplayConfig, DisplayRuntime};
use fotella_ui::loader::Decoded;
use fotella_ui::surface::{SurfaceDeclaration, COMPOSITOR_OBSERVATIONS};

const W: u32 = 160;
const H: u32 = 120;

fn gpu() -> Result<Arc<GpuContext>, String> {
    match GpuContext::new() {
        Ok(g) => Ok(Arc::new(g)),
        Err(e) if cfg!(target_os = "macos") => {
            panic!("{e}: macOS has Metal, so this is a failure, not a skip")
        }
        Err(e) => Err(e),
    }
}

fn source_pixels() -> Vec<u8> {
    (0..W * H)
        .flat_map(|i| {
            let (x, y) = (i % W, i / W);
            [
                (x * 255 / W) as u8,
                (y * 255 / H) as u8,
                ((x + y) % 256) as u8,
                255,
            ]
        })
        .collect()
}

/// Geometry, a run of four GPU-capable tone nodes, then three nodes with no
/// GPU kernel: a pixel-local one, a neighbourhood one and an effect.
fn record() -> StackRecord {
    StackRecord::V2(
        FloatStack::from_ops([
            Op::Rotate(Rotate::Cw90),
            Op::Levels(Levels::new(0.02, 0.95).unwrap()),
            Op::Exposure(0.6),
            Op::Contrast(1.3),
            Op::Saturation(1.4),
            Op::FillLight(0.3),
            Op::Sharpen(0.8),
            Op::Sepia(0.4),
        ])
        .unwrap(),
    )
}

/// The production verdict's input: the declaration increment 8 read from the
/// live window on macos-build-host.
fn declaration() -> SurfaceDeclaration {
    SurfaceDeclaration {
        layer_class: "WgpuObserverLayer".into(),
        pixel_format: 80,
        colorspace: None,
        extended_dynamic_range: false,
        window_colorspace: None,
        display: None,
    }
}

/// The kernel the device logs for a GPU node, by the node's name.
fn kernel_of(name: &str) -> &'static str {
    match name {
        "Levels" => "levels",
        "Exposure" => "exposure",
        "Contrast" => "contrast",
        "White balance" => "white_balance",
        "Saturation" => "saturation",
        "Display transform" => "display_lut",
        other => panic!("{other} has no GPU kernel"),
    }
}

#[derive(Clone)]
struct Job {
    nodes: BackendRecord,
    dispatches: Vec<Dispatch>,
    preview: Option<Vec<u8>>,
    /// Increment 8's `Display transform:` row for the same verdict.
    display_report_row: Option<String>,
    /// The fallback reason the live transform carries.
    verdict_reason: Option<String>,
    /// What the GPU lookup table answered when armed for that transform.
    lut_refusal: Option<String>,
    gpu_lease_bytes: Option<u64>,
}

fn run(gpu: &Result<Arc<GpuContext>, String>, request: ComputeBackend, export: bool) -> Job {
    let governor = MemoryGovernor::new(256 << 20).unwrap();
    let rgba = source_pixels();
    let mut source = Srgb8TileSource::new(W, H, &rgba).unwrap();
    let record = record();
    let dir = std::env::temp_dir().join(format!(
        "fotella-inc9-{}-{request:?}-{export}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join("export.png");
    let colour = fotella_image::SourceColour::AssumedSrgb;
    let target = export.then(|| ExportTarget {
        format: fotella_export::ExportFormat::Png,
        path: &out,
        source_colour: &colour,
        metadata: fotella_export::MetadataPolicy::Strip(&out),
    });
    let plan = plan_float_work(
        &FloatWork {
            record: &record,
            source: &source,
            retained_bytes: 0,
            interactive: !export,
            export: target.map(|t| t.shape().unwrap()),
            available_temporary_bytes: 1 << 34,
        },
        &governor,
    )
    .unwrap();
    let backends = Backends {
        request,
        gpu: gpu
            .as_ref()
            .map(|g| g.as_ref() as &dyn PixelAccelerator)
            .map_err(String::as_str),
        cost: fotella_gpu::MEASURED_COST_MODEL,
    };
    if let Ok(g) = gpu {
        let _ = g.take_dispatches();
    }
    let done =
        execute_plan_with(&record, &plan, &mut source, 7, &governor, target, &backends).unwrap();
    let mut nodes = BackendRecord::default();
    nodes.push(fotella_edit::decode_node(false, request));
    nodes.nodes.extend(done.nodes.nodes);
    let mut job = Job {
        nodes,
        dispatches: Vec::new(),
        preview: None,
        display_report_row: None,
        verdict_reason: None,
        lut_refusal: None,
        gpu_lease_bytes: gpu
            .as_ref()
            .ok()
            .map(|g| g.lease_bytes(H, W, 3).unwrap() + g.lease_bytes(H, W, 1).unwrap()),
    };
    if let Output::Image(leased) = done.output {
        let rgba = leased.image().to_srgb8();
        let (width, height) = (leased.image().width(), leased.image().height());
        drop(leased);
        // The runtime checks the live declaration against the retained table
        // only; it is empty, so the verdict is the production fallback.
        assert!(COMPOSITOR_OBSERVATIONS.is_empty());
        let mut display = DisplayRuntime::new(DisplayConfig {
            governor: governor.clone(),
            source: Arc::from(fotella_image::display::platform_source()),
            gpu: gpu.clone(),
        });
        display.set_request(request);
        let _ = display.set_surface(Ok(declaration()));
        let (shown, node) = display.handoff().thumb_recorded(Decoded {
            width,
            height,
            rgba: rgba.clone(),
            source: None,
        });
        shown.expect("the display frame is encoded");
        job.nodes.push(node);
        job.display_report_row = Some(display.rows()[1].clone());
        job.verdict_reason = match display.transform().target() {
            fotella_image::display::DisplayTarget::SrgbFallback { reason } => Some(reason.clone()),
            fotella_image::display::DisplayTarget::Managed { .. }
            | fotella_image::display::DisplayTarget::Profile { .. } => None,
        };
        job.lut_refusal = display.lut().err().map(str::to_string);
        job.preview = Some(rgba);
    }
    if let Ok(g) = gpu {
        job.dispatches = g.take_dispatches();
    }
    assert!(
        governor.snapshot().is_settled(),
        "every lease, GPU ones included, came back"
    );
    let _ = std::fs::remove_dir_all(&dir);
    job
}

/// The acceptance rule, as a function so a planted disagreement shows as the
/// error it produces.
fn verify(job: &Job) -> Result<(), String> {
    job.nodes.check()?;
    for n in &job.nodes.nodes {
        if n.requested != ComputeBackend::Cpu
            && !n.ran.is_gpu()
            && n.reason.as_deref().unwrap_or("").is_empty()
        {
            return Err(format!(
                "`{}` ran on the CPU under a {:?} request with no reason",
                n.row(),
                n.requested
            ));
        }
    }
    let reported: Vec<&str> = job
        .nodes
        .nodes
        .iter()
        .filter(|n| n.ran.is_gpu())
        .map(|n| kernel_of(n.decl.name))
        .collect();
    let dispatched: Vec<&str> = job.dispatches.iter().map(|d| d.kernel).collect();
    if reported != dispatched {
        return Err(format!(
            "the report says {reported:?} ran on the GPU; the device dispatched {dispatched:?}"
        ));
    }
    let display = job
        .nodes
        .nodes
        .iter()
        .find(|n| n.stage == NodeStage::Display);
    if let Some(d) = display {
        let reason = job
            .verdict_reason
            .as_ref()
            .ok_or("the live verdict is managed, which needs a recorded compositor observation")?;
        if d.ran != Ran::Cpu || d.detail != " to sRGB" {
            return Err(format!(
                "the display node under an sRGB fallback reads `{}`",
                d.row()
            ));
        }
        if d.reason.as_ref() != Some(reason) {
            return Err(format!(
                "the display node's reason {:?} is not the verdict's {reason:?}",
                d.reason
            ));
        }
        if Some(&d.row()) != job.display_report_row.as_ref() {
            return Err(format!(
                "the display node row `{}` differs from increment 8's row {:?}",
                d.row(),
                job.display_report_row
            ));
        }
    }
    Ok(())
}

#[test]
fn backend_report_matches_executed_nodes() {
    let gpu = gpu();
    if let Ok(g) = &gpu {
        println!("adapter: {}", g.adapter());
    }

    // GPU requested, interactive preview.
    let job = run(&gpu, ComputeBackend::Gpu, false);
    println!("GPU requested, preview:");
    for row in job.nodes.rows() {
        println!("  {row}");
    }
    println!("  dispatched: {:?}", job.dispatches);
    let memory = job.nodes.gpu_memory();
    println!(
        "  GPU memory: {} bytes requested, {} bytes padding charged, leased together",
        memory.requested_bytes, memory.padding_estimate_bytes
    );
    verify(&job).unwrap();
    let names: Vec<&str> = job.nodes.nodes.iter().map(|n| n.decl.name).collect();
    assert_eq!(
        names,
        [
            "Decode",
            "Rotate",
            "Levels",
            "Exposure",
            "Contrast",
            "Fill light",
            "Saturation",
            "Sharpen",
            "Sepia",
            "Display transform"
        ],
        "one row per executed node, in the canonical order"
    );
    let display = job.nodes.nodes.last().unwrap();
    assert!(
        display
            .row()
            .starts_with("Display transform: CPU to sRGB (fallback: "),
        "{}",
        display.row()
    );
    assert_eq!(
        job.lut_refusal, job.verdict_reason,
        "the GPU table refused with the verdict's reason"
    );
    assert!(job.dispatches.iter().all(|d| d.kernel != "display_lut"));
    if gpu.is_ok() {
        // Fill light sits between Contrast and Saturation in the canonical
        // order and has no GPU kernel, so the tone nodes ran as two GPU runs.
        assert_eq!(job.dispatches.len(), 4, "four tone kernels dispatched");
        assert_eq!(
            memory.leased_bytes().unwrap(),
            job.gpu_lease_bytes.unwrap(),
            "the two runs' leases: requested bytes plus the padding charged"
        );
        assert!(
            memory.padding_estimate_bytes > 0,
            "padding enters the lease"
        );
        assert!(job
            .nodes
            .rows()
            .contains(&"Exposure preview: GPU (in the Levels GPU run)".to_string()));
        assert!(job
            .nodes
            .rows()
            .contains(&"Saturation preview: GPU".to_string()));
    }

    // The same job with every node on the CPU: the pixels agree within the
    // fixture tolerance, and nothing was dispatched.
    let cpu = run(&gpu, ComputeBackend::Cpu, false);
    verify(&cpu).unwrap();
    assert!(cpu.dispatches.is_empty());
    assert!(cpu.nodes.nodes.iter().all(|n| n.ran == Ran::Cpu));
    let (a, b) = (job.preview.as_ref().unwrap(), cpu.preview.as_ref().unwrap());
    let worst = a.iter().zip(b).map(|(x, y)| x.abs_diff(*y)).max().unwrap();
    println!(
        "GPU against CPU preview: worst {worst} codes over {} channels",
        a.len()
    );
    assert!(worst <= 1, "{worst}");
    let display = cpu.nodes.nodes.last().unwrap();
    assert!(
        display.reason.is_some(),
        "the display node names its fallback under a CPU request too: {}",
        display.row()
    );

    // Automatic: the measured model predicts no GPU win for this frame.
    let auto = run(&gpu, ComputeBackend::Auto, false);
    println!("Automatic, preview:");
    for row in auto.nodes.rows() {
        println!("  {row}");
    }
    verify(&auto).unwrap();
    assert!(auto.dispatches.is_empty());
    if gpu.is_ok() {
        let tone = &auto.nodes.nodes[2];
        assert!(
            tone.reason
                .as_deref()
                .unwrap()
                .starts_with("Automatic chose the CPU: predicted CPU"),
            "{}",
            tone.row()
        );
    }

    // Export under a GPU request: canonical CPU, and every row says so.
    let export = run(&gpu, ComputeBackend::Gpu, true);
    println!("GPU requested, export:");
    for row in export.nodes.rows() {
        println!("  {row}");
    }
    verify(&export).unwrap();
    assert!(export.dispatches.is_empty());
    assert_eq!(export.nodes.nodes.last().unwrap().decl.name, "Export");
    assert_eq!(
        export.nodes.rows().last().unwrap(),
        "Export: CPU canonical (fallback: export ignores the backend preference in year one)"
    );
    assert!(export
        .nodes
        .nodes
        .iter()
        .skip(1)
        .all(|n| n.ran == Ran::CpuCanonical
            && n.reason.as_deref() == Some(fotella_edit::backend::EXPORT_IGNORES_PREFERENCE)));
}

/// The acceptance rule fails a report that disagrees with the device, in
/// both directions, and a fallback without its reason. Each case changes one
/// field of a copy of a real job's record, after the job ran.
#[test]
fn the_acceptance_rule_rejects_a_disagreeing_report() {
    let gpu = gpu();
    if gpu.is_err() {
        return;
    }
    let job = run(&gpu, ComputeBackend::Gpu, false);
    verify(&job).unwrap();

    // The GPU ran Levels; the report says the CPU did, with a reason.
    let mut says_cpu = job.clone();
    let n = &mut says_cpu.nodes.nodes[2];
    n.ran = Ran::Cpu;
    n.gpu = None;
    n.reason = Some("recorded as CPU".into());
    let e = verify(&says_cpu).unwrap_err();
    println!("a GPU node reported as CPU: {e}");
    assert!(e.contains("the device dispatched"), "{e}");

    // The CPU ran Levels under Automatic; the report says the GPU did.
    let mut says_gpu = run(&gpu, ComputeBackend::Auto, false);
    verify(&says_gpu).unwrap();
    let n = &mut says_gpu.nodes.nodes[2];
    n.ran = Ran::Gpu;
    n.gpu = Some(Default::default());
    n.reason = None;
    let e = verify(&says_gpu).unwrap_err();
    println!("a CPU node reported as GPU: {e}");
    assert!(e.contains("the device dispatched"), "{e}");

    // Fill light fell back; the report drops its reason.
    let mut silent = job.clone();
    silent
        .nodes
        .nodes
        .iter_mut()
        .find(|n| n.decl.name == "Fill light")
        .unwrap()
        .reason = None;
    let e = verify(&silent).unwrap_err();
    println!("a fallback without a reason: {e}");
    assert!(e.contains("without a reason"), "{e}");

    // The display node's reason is rewritten in the report layer.
    let mut rewritten = job.clone();
    rewritten.nodes.nodes.last_mut().unwrap().reason = Some("sRGB fallback".into());
    let e = verify(&rewritten).unwrap_err();
    println!("a display reason not taken from the verdict: {e}");
    assert!(e.contains("is not the verdict's"), "{e}");
}
