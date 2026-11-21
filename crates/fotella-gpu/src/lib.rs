//! `fotella-gpu`: preview kernels and the display lookup table on wgpu.
//!
//! [`GpuContext`] opens one device and implements
//! [`fotella_image::accel::PixelAccelerator`] for the pixel-local tone kernels.
//! Every run leases from the caller's governor as [`MemoryKind::Gpu`] before
//! it creates anything: its buffers' requested sizes, the padding the
//! device's [`GpuOverheadModel`] charges over them, and an allowance for the
//! pipeline, bind group layout and bind groups the run holds, so padding and
//! object memory enter admission. [`MEASURED_GPU_OVERHEAD`] was measured on
//! one device (Apple M4, Metal, wgpu 27.0.1) and covers every reading taken
//! there on the fixture set, and nothing more is claimed; every other device
//! is charged [`ESTIMATED_GPU_OVERHEAD`], which is an estimate. Device memory
//! only: CPU memory the driver allocates for these objects is not modelled.
//!
//! The context keeps a dispatch log: one entry per kernel dispatch, written
//! after the submission that carried it, by the device code and not by the
//! executor that records the backend report. The acceptance test holds the
//! report against this log.
//!
//! [`display_lut`] holds the display transform's GPU path. It arms only from
//! a managed display target, so while increment 8's verdict is an sRGB
//! fallback it refuses, carrying that verdict's reason.

pub mod display_lut;

use std::sync::Mutex;

use fotella_core::backend::{GpuBuffer, GpuMemory, GpuObjects, GpuOverheadModel, OverheadBasis};
use fotella_core::platform_capability::{
    classify_adapter, gpu_report_from_identity, Capability, CapabilityReport, CapabilityStatus,
    GpuAdapter, UnavailableReason,
};
use fotella_core::{MemoryGovernor, MemoryKind};
use fotella_image::accel::{AcceleratorRun, PixelAccelerator, PixelKernel};
use fotella_image::LinearImage;

/// The GPU-adapter capability: request the adapter [`GpuContext::new`]
/// would open (high performance, no forced fallback) on every backend this
/// build enables, without opening a device, and report its identity through
/// [`adapter_report`]. No adapter is a typed `Failed` carrying wgpu's error.
/// [claude-code 2026-10-31]
pub fn probe_adapter() -> CapabilityReport<GpuAdapter> {
    probe_adapter_on(wgpu::Backends::all())
}

/// [`probe_adapter`] restricted to `backends`, so a test can ask an instance
/// with no backend at all and see the no-adapter path. [claude-code 2026-10-31]
pub fn probe_adapter_on(backends: wgpu::Backends) -> CapabilityReport<GpuAdapter> {
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
        backends,
        ..Default::default()
    });
    match pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
    })) {
        Ok(adapter) => {
            let info = adapter.get_info();
            adapter_report(
                &info.name,
                info.vendor,
                info.device,
                info.backend,
                info.device_type,
            )
        }
        Err(e) => CapabilityReport::unavailable(
            Capability::GpuAdapter,
            UnavailableReason::Failed,
            format!("wgpu found no adapter on backends {backends:?}: {e}"),
        ),
    }
}

/// The report for one adapter as wgpu describes it. wgpu reports a vendor or
/// device id of 0 when the backend has none (Metal reports 0 for both on
/// every Apple GPU), so 0 becomes `None` in the payload rather than a fake
/// id. The class is core's [`classify_adapter`] over the name, the reported
/// vendor and wgpu's `DeviceType` (its `Debug` spelling, which core's hint
/// table matches: `Cpu` is Software, `VirtualGpu` Paravirtual). When the
/// backend reported no vendor, the class alone is computed with a vendor read
/// from the adapter name's maker (Apple, NVIDIA, AMD, Intel); the payload's
/// `vendor` stays `None`, so nothing the backend did not say is reported as
/// said. Software and paravirtual names win before that read, as in core.
/// [claude-code 2026-10-31]
pub fn adapter_report(
    name: &str,
    vendor: u32,
    device: u32,
    backend: wgpu::Backend,
    device_type: wgpu::DeviceType,
) -> CapabilityReport<GpuAdapter> {
    let vendor = (vendor != 0).then_some(vendor);
    let device = (device != 0).then_some(device);
    let hint = format!("{device_type:?}");
    let mut report =
        gpu_report_from_identity(name, vendor, device, &format!("{backend:?}"), Some(&hint));
    if vendor.is_none() {
        if let CapabilityStatus::Available(adapter) = &mut report.status {
            adapter.class = classify_adapter(name, vendor_from_name(name), Some(&hint));
        }
    }
    report
}

/// The PCI vendor id of the maker an adapter name starts with or names, for
/// classification only. [claude-code 2026-10-31]
fn vendor_from_name(name: &str) -> Option<u32> {
    let n = name.to_ascii_lowercase();
    if n.starts_with("apple ") {
        Some(0x106B)
    } else if n.contains("nvidia") || n.contains("geforce") || n.contains("quadro") {
        Some(0x10DE)
    } else if n.starts_with("amd ") || n.contains("radeon") {
        Some(0x1002)
    } else if n.starts_with("intel") {
        Some(0x8086)
    } else {
        None
    }
}

/// Threads per workgroup in both shaders.
const WORKGROUP: u32 = 64;

/// Bytes of one kernel's parameter block. Uniform offsets align to 256.
const PARAM_BYTES: u64 = 256;

/// The overhead model measured on an Apple M4 through the Metal HAL by
/// `tests/gpu_memory.rs`, reading the device's `currentAllocatedSize` around
/// each allocation and each object's own `allocatedSize` where Metal has
/// one. Buffers of 16 KiB or more were rounded up to 16 KiB with no further
/// term; smaller buffers were suballocated from 128 KiB chunks; a buffer
/// created mapped without host-write usage doubled at its peak; textures
/// tiled to 64 texels with a metadata term up to 1/62 of the padded bytes,
/// and a texture's own `allocatedSize`, which counts everything Metal
/// attributes to it, never exceeded that, so no separate texture object
/// term is charged.
///
/// wgpu exposes no Metal handle for a pipeline, so the pipeline allowance
/// comes from the same Metal device building the production shaders as
/// wgpu-hal does (naga's MSL, a library, a compute pipeline state). Each
/// pipeline's own `allocatedSize` was under 1 KiB, but the first one built
/// moved the device counter by 64 KiB, a shader pool opening, so a pipeline
/// is charged 64 KiB: a run is covered even when its pipeline opens the
/// pool. The library a pipeline keeps has no `allocatedSize`, so whatever
/// it holds is seen only through that device delta. A bind group layout is a
/// CPU-side list in wgpu-hal 27's Metal backend, and a bind group without
/// binding arrays creates no Metal object (only binding arrays get an
/// argument buffer), so both are charged nothing on this device. Each
/// constant covers what was seen on this device only.
pub const MEASURED_GPU_OVERHEAD: GpuOverheadModel = GpuOverheadModel {
    basis: OverheadBasis::Measured("Apple M4 (Metal), wgpu 27.0.1, 2026-10-25"),
    granule_bytes: 16 * 1024,
    small_chunk_bytes: 128 * 1024,
    texture_tile_texels: 64,
    texture_metadata_divisor: 32,
    texture_object_bytes: 0,
    pipeline_object_bytes: 64 * 1024,
    bind_group_layout_object_bytes: 0,
    bind_group_object_bytes: 0,
};

/// The overhead model for any device that is not the measured one. An
/// estimate: each nonzero term is the measured device's at least doubled,
/// and the granule is the 64 KiB figure this crate charged before any
/// measurement. Where the measured device showed nothing (texture object,
/// bind group layout and bind group), the zero rests on Metal-specific
/// facts, so each is charged one estimate granule instead.
pub const ESTIMATED_GPU_OVERHEAD: GpuOverheadModel = GpuOverheadModel {
    basis: OverheadBasis::Estimate(
        "not measured on this device; the Apple M4 figures, each at least doubled",
    ),
    granule_bytes: 64 * 1024,
    small_chunk_bytes: 256 * 1024,
    texture_tile_texels: 128,
    texture_metadata_divisor: 16,
    texture_object_bytes: 64 * 1024,
    pipeline_object_bytes: 128 * 1024,
    bind_group_layout_object_bytes: 64 * 1024,
    bind_group_object_bytes: 64 * 1024,
};

/// The objects one pixel run holds: the pixel pipeline, its bind group
/// layout and one bind group per kernel (identity kernels skip theirs, so
/// this is an upper bound).
fn pixel_objects(kernels: usize) -> GpuObjects {
    GpuObjects {
        pipelines: 1,
        bind_group_layouts: 1,
        bind_groups: kernels as u64,
    }
}

/// The objects one display lookup table run holds: the table's pipeline,
/// its bind group layout and one bind group.
pub(crate) const LUT_OBJECTS: GpuObjects = GpuObjects {
    pipelines: 1,
    bind_group_layouts: 1,
    bind_groups: 1,
};

/// The overhead model for an adapter: the measured one on the device it was
/// measured on, the estimate everywhere else.
pub fn overhead_model(info: &wgpu::AdapterInfo) -> GpuOverheadModel {
    if info.backend == wgpu::Backend::Metal && info.name == "Apple M4" {
        MEASURED_GPU_OVERHEAD
    } else {
        ESTIMATED_GPU_OVERHEAD
    }
}

/// The pixel kernels' WGSL. Public so the memory test can build the same
/// source natively on Metal and read the pipeline's own size.
pub const PIXEL_SHADER: &str = r#"
struct Params {
    kind: u32,
    count: u32,
    stride: u32,
    pad: u32,
    a: f32,
    b: f32,
    c: f32,
    d: f32,
};

@group(0) @binding(0) var<storage, read_write> px: array<vec4<f32>>;
@group(0) @binding(1) var<uniform> p: Params;

const FMAX: f32 = 3.40282347e38;

// The CPU kernels' rule: a NaN keeps the prior value, an infinity saturates
// to the largest finite value with its sign.
fn sane(v: f32, prior: f32) -> f32 {
    if (abs(v) <= FMAX) { return v; }
    if (v > 0.0) { return FMAX; }
    if (v < 0.0) { return -FMAX; }
    return prior;
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.x + gid.y * p.stride;
    if (i >= p.count) { return; }
    let v = px[i];
    let prior = v.xyz;
    var o = prior;
    switch p.kind {
        // Exposure: a = 2^stops, computed on the CPU.
        case 0u: { o = prior * p.a; }
        // Contrast about 0.18: a = mult.
        case 1u: { o = (prior - vec3<f32>(0.18)) * p.a + vec3<f32>(0.18); }
        // White balance: a = red gain, b = blue gain, both from the CPU.
        case 2u: { o = vec3<f32>(prior.x * p.a, prior.y, prior.z * p.b); }
        // Saturation about Rec.709 luminance: a = mult.
        case 3u: {
            let y = 0.2126 * prior.x + 0.7152 * prior.y + 0.0722 * prior.z;
            o = vec3<f32>(y) + (prior - vec3<f32>(y)) * p.a;
        }
        // Levels: a = black, b = white - black.
        case 4u: { o = (prior - vec3<f32>(p.a)) / p.b; }
        default: {}
    }
    px[i] = vec4<f32>(sane(o.x, prior.x), sane(o.y, prior.y), sane(o.z, prior.z), v.w);
}
"#;

/// The `Automatic` policy's cost model for this device class. Estimates,
/// from the release run of `tests/cost_model.rs` on one machine; not a
/// calibration of the machine the app runs on. On that machine a run's fixed
/// cost (buffer creation, submit and wait) was about 9 ms, so the model
/// predicts a CPU win for every frame and kernel count it was measured at, up
/// to 2048 x 2048 with eight kernels, and the measurements agreed.
pub const MEASURED_COST_MODEL: fotella_core::backend::CostModel =
    fotella_core::backend::CostModel {
        measured_on: "Apple M4 (Metal), release build, 2026-10-23",
        cpu_ns_per_pixel_kernel: 0.8269,
        gpu_fixed_ns: 9_122_750.0,
        transfer_ns_per_byte: 0.1029,
        gpu_ns_per_pixel_kernel: 0.2618,
    };

/// One kernel dispatch the device submitted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dispatch {
    /// The kernel's name ([`PixelKernel::name`], or `display_lut`).
    pub kernel: &'static str,
    /// Pixels the dispatch covered.
    pub pixels: u64,
}

/// One wgpu device for preview work.
pub struct GpuContext {
    device: wgpu::Device,
    queue: wgpu::Queue,
    adapter: String,
    limits: wgpu::Limits,
    overhead: GpuOverheadModel,
    pixel: wgpu::ComputePipeline,
    lut: wgpu::ComputePipeline,
    log: Mutex<Vec<Dispatch>>,
}

impl std::fmt::Debug for GpuContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuContext")
            .field("adapter", &self.adapter)
            .finish()
    }
}

/// Bytes of `n` linear RGBA `f32` pixels.
fn frame_bytes(width: u32, height: u32) -> Result<u64, String> {
    u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|n| n.checked_mul(16))
        .ok_or_else(|| format!("a {width} x {height} frame overflows the byte count"))
}

/// A buffer that is not staged.
pub(crate) const fn plain(bytes: u64) -> GpuBuffer {
    GpuBuffer {
        bytes,
        staged: false,
    }
}

/// A buffer created mapped without host-write usage, which wgpu stages.
pub(crate) const fn staged(bytes: u64) -> GpuBuffer {
    GpuBuffer {
        bytes,
        staged: true,
    }
}

/// A process-wide cached default `wgpu::Instance`, so startup probes and
/// `GpuContext::new` reuse one backend instance rather than constructing
/// redundant `wgpu::Instance::new(Backends::all())` contexts.
pub fn shared_instance() -> &'static wgpu::Instance {
    static INSTANCE: std::sync::OnceLock<wgpu::Instance> = std::sync::OnceLock::new();
    INSTANCE.get_or_init(|| {
        let backends = wgpu::Backends::from_env().unwrap_or(wgpu::Backends::all());
        wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends,
            flags: wgpu::InstanceFlags::empty(),
            ..Default::default()
        })
    })
}

impl GpuContext {
    /// Open the default adapter, or say why there is none.
    pub fn new() -> Result<Self, String> {
        let instance = shared_instance();
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
        }))
        .map_err(|e| format!("no GPU adapter: {e}"))?;
        let info = adapter.get_info();
        let limits = adapter.limits();
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("fotella preview"),
            required_limits: limits.clone(),
            ..Default::default()
        }))
        .map_err(|e| format!("the GPU adapter {} refused a device: {e}", info.name))?;
        let pipeline = |label: &str, source: &str| {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(label),
                layout: None,
                module: &module,
                entry_point: Some("main"),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let pixel = pipeline("fotella pixel kernels", PIXEL_SHADER);
        let lut = pipeline("fotella display lut", display_lut::SHADER);
        Ok(Self {
            adapter: format!("{} ({:?})", info.name, info.backend),
            device,
            queue,
            limits,
            overhead: overhead_model(&info),
            pixel,
            lut,
            log: Mutex::new(Vec::new()),
        })
    }

    /// The adapter's name and backend.
    pub fn adapter(&self) -> &str {
        &self.adapter
    }

    /// The overhead model this device's leases are charged by.
    pub fn overhead(&self) -> &GpuOverheadModel {
        &self.overhead
    }

    /// What a lease of `buffers` and `objects` holds on this device, or why
    /// it overflows.
    pub(crate) fn charge(
        &self,
        buffers: &[GpuBuffer],
        objects: GpuObjects,
    ) -> Result<(GpuMemory, u64), String> {
        let memory = self
            .overhead
            .charge(buffers, objects)
            .map_err(|e| format!("GPU buffer charge: {e}"))?;
        let leased = memory
            .leased_bytes()
            .map_err(|e| format!("GPU buffer charge: {e}"))?;
        Ok((memory, leased))
    }

    /// Take the dispatch log, leaving it empty.
    pub fn take_dispatches(&self) -> Vec<Dispatch> {
        std::mem::take(&mut *self.log.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn logged(&self, kernel: &'static str, pixels: u64) {
        self.log
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(Dispatch { kernel, pixels });
    }

    /// The largest single buffer this device binds as storage.
    fn binding_limit(&self) -> u64 {
        u64::from(self.limits.max_storage_buffer_binding_size).min(self.limits.max_buffer_size)
    }

    /// Workgroup counts covering `count` invocations, and the row stride the
    /// shader uses to rebuild the index.
    fn grid(&self, count: u64) -> Result<(u32, u32, u32), String> {
        let groups = count.div_ceil(u64::from(WORKGROUP));
        let max = u64::from(self.limits.max_compute_workgroups_per_dimension);
        let x = groups.min(max).max(1);
        let y = groups.div_ceil(x).max(1);
        if y > max {
            return Err(format!("{count} pixels exceed the device's dispatch grid"));
        }
        Ok((x as u32, y as u32, (x * u64::from(WORKGROUP)) as u32))
    }

    fn buffer(
        &self,
        label: &str,
        size: u64,
        usage: wgpu::BufferUsages,
        mapped: bool,
    ) -> wgpu::Buffer {
        self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size,
            usage,
            mapped_at_creation: mapped,
        })
    }

    /// Wait for `buffer` to map for reading.
    fn map_read(&self, buffer: &wgpu::Buffer) -> Result<(), String> {
        let (tx, rx) = std::sync::mpsc::channel();
        buffer.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|e| format!("waiting for the GPU: {e}"))?;
        rx.recv()
            .map_err(|_| "the GPU readback was dropped".to_string())?
            .map_err(|e| format!("mapping the GPU readback: {e}"))
    }

    /// The buffers [`PixelAccelerator::run`] creates.
    fn pixel_buffers(
        &self,
        width: u32,
        height: u32,
        kernels: usize,
    ) -> Result<[GpuBuffer; 4], String> {
        let frame = frame_bytes(width, height)?;
        if frame > self.binding_limit() {
            return Err(format!(
                "the {width} x {height} frame is {frame} bytes, over this device's {} byte storage binding limit",
                self.binding_limit()
            ));
        }
        // Upload staging (mapped for host writes, so wgpu does not stage it),
        // storage, readback staging, and parameters (mapped at creation
        // without host-write usage, so wgpu stages them).
        let params = (PARAM_BYTES * kernels as u64).max(PARAM_BYTES);
        Ok([plain(frame), plain(frame), plain(frame), staged(params)])
    }
}

fn params(kernel: &PixelKernel, count: u32, stride: u32) -> [u32; 8] {
    let (kind, a, b) = match *kernel {
        PixelKernel::Exposure { stops } => (0, 2f32.powf(stops), 0.0),
        PixelKernel::Contrast { mult } => (1, mult, 0.0),
        PixelKernel::WhiteBalance { shift } => {
            let g = 2f32.powf(fotella_image::float::tone::WHITE_BALANCE_STOPS * shift / 100.0);
            (2, g, 1.0 / g)
        }
        PixelKernel::Saturation { mult } => (3, mult, 0.0),
        PixelKernel::Levels { black, white } => (4, black, white - black),
    };
    [
        kind,
        count,
        stride,
        0,
        f32::to_bits(a),
        f32::to_bits(b),
        0,
        0,
    ]
}

/// Whether `kernel` is the identity, which the CPU kernels skip.
fn is_identity(kernel: &PixelKernel) -> bool {
    match *kernel {
        PixelKernel::Exposure { stops } => stops == 0.0,
        PixelKernel::Contrast { mult } | PixelKernel::Saturation { mult } => mult == 1.0,
        PixelKernel::WhiteBalance { shift } => shift == 0.0,
        PixelKernel::Levels { black, white } => black == 0.0 && white == 1.0,
    }
}

impl PixelAccelerator for GpuContext {
    fn device(&self) -> String {
        self.adapter.clone()
    }

    fn lease_bytes(&self, width: u32, height: u32, kernels: usize) -> Result<u64, String> {
        Ok(self
            .charge(
                &self.pixel_buffers(width, height, kernels)?,
                pixel_objects(kernels),
            )?
            .1)
    }

    fn run(
        &self,
        image: &mut LinearImage,
        kernels: &[PixelKernel],
        governor: &MemoryGovernor,
    ) -> Result<AcceleratorRun, String> {
        for k in kernels {
            k.validate()
                .map_err(|e| format!("{} refused its parameters: {e}", k.name()))?;
        }
        let (width, height) = (image.width(), image.height());
        let buffers = self.pixel_buffers(width, height, kernels.len())?;
        let (memory, leased) = self.charge(&buffers, pixel_objects(kernels.len()))?;
        let lease = governor
            .try_acquire(MemoryKind::Gpu, leased)
            .map_err(|e| format!("GPU buffers: {e}"))?;
        let count = u64::from(width) * u64::from(height);
        let (gx, gy, stride) = self.grid(count)?;
        let count32 =
            u32::try_from(count).map_err(|_| format!("{count} pixels exceed a 32-bit index"))?;
        let frame = buffers[0].bytes;

        let upload = self.buffer(
            "fotella upload",
            frame,
            wgpu::BufferUsages::MAP_WRITE | wgpu::BufferUsages::COPY_SRC,
            true,
        );
        upload
            .slice(..)
            .get_mapped_range_mut()
            .copy_from_slice(bytemuck::cast_slice(image.pixels()));
        upload.unmap();
        let storage = self.buffer(
            "fotella pixels",
            frame,
            wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
            false,
        );
        let readback = self.buffer(
            "fotella readback",
            frame,
            wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            false,
        );
        let uniforms = self.buffer(
            "fotella kernel parameters",
            buffers[3].bytes,
            wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            true,
        );
        {
            let mut map = uniforms.slice(..).get_mapped_range_mut();
            for (i, k) in kernels.iter().enumerate() {
                let at = i * PARAM_BYTES as usize;
                map[at..at + 32].copy_from_slice(bytemuck::cast_slice(&params(k, count32, stride)));
            }
        }
        uniforms.unmap();

        let layout = self.pixel.get_bind_group_layout(0);
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("fotella pixel run"),
            });
        encoder.copy_buffer_to_buffer(&upload, 0, &storage, 0, frame);
        let mut submitted = Vec::new();
        for (i, k) in kernels.iter().enumerate() {
            if is_identity(k) {
                continue;
            }
            let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(k.name()),
                layout: &layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: storage.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &uniforms,
                            offset: i as u64 * PARAM_BYTES,
                            size: wgpu::BufferSize::new(32),
                        }),
                    },
                ],
            });
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some(k.name()),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pixel);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(gx, gy, 1);
            submitted.push(k.name());
        }
        encoder.copy_buffer_to_buffer(&storage, 0, &readback, 0, frame);
        self.queue.submit([encoder.finish()]);
        for name in &submitted {
            self.logged(name, count);
        }
        self.map_read(&readback)?;
        let result = {
            let data = readback.slice(..).get_mapped_range();
            image
                .overwrite_rgb(bytemuck::cast_slice(&data))
                .map_err(|e| format!("the GPU result was refused: {e}"))
        };
        readback.unmap();
        drop((upload, storage, readback, uniforms));
        drop(lease);
        result?;
        Ok(AcceleratorRun {
            requested_bytes: memory.requested_bytes,
            padding_estimate_bytes: memory.padding_estimate_bytes,
            dispatches: submitted.len() as u32,
        })
    }
}
