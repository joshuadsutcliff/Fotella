//! The display transform's GPU path: a lookup table that samples the
//! matrix-shaper stage.
//!
//! The CPU display transform is the reference. Its stage is a Rec.709-to-
//! target matrix, a clip to 0..1 and each channel's inverse transfer curve.
//! The GPU applies the same matrix and clip, then reads each curve from a
//! table of [`LUT_ENTRIES`] samples taken through the engine, indexed by the
//! square root of the clipped value so the steep start of a power curve gets
//! fine steps. It never samples the engine's direct transform from the
//! working space, which clamps negative channels before its matrix.
//!
//! [`LutTables::sample`] builds the tables from any transform, so their
//! accuracy is testable as a kernel. [`ArmedDisplayLut::arm`] is the only way
//! to use them for display. It reads the transform's live target: a managed
//! target is validated on the patch set and armed; an sRGB fallback is
//! refused with the fallback's own reason, unchanged. Increment 8's verdict
//! is a fallback everywhere until a compositor observation is recorded, so
//! today every arm is refused. Recording an observation turns the verdict
//! managed, and the same tables, kernel and report row then apply.

use fotella_core::{MemoryGovernor, MemoryKind, MemoryLease};
use fotella_image::display::{DisplayTarget, DisplayTransform};
use fotella_image::LinearImage;

use crate::{plain, staged, GpuContext, LUT_OBJECTS};

/// Samples per channel curve.
pub const LUT_ENTRIES: usize = 4096;

/// Largest difference from the CPU transform, in 8-bit code values, that
/// arming accepts on the validation patch set: increment 8's fixture
/// tolerance.
pub const LUT_TOLERANCE_CODES: u8 = 1;

/// The lookup table's WGSL. Public so the memory test can build the same
/// source natively on Metal and read the pipeline's own size.
pub const SHADER: &str = r#"
struct LutParams {
    count: u32,
    entries: u32,
    stride: u32,
    pad: u32,
    r0: vec4<f32>,
    r1: vec4<f32>,
    r2: vec4<f32>,
};

@group(0) @binding(0) var<storage, read> src: array<vec4<f32>>;
@group(0) @binding(1) var<storage, read_write> dst: array<u32>;
@group(0) @binding(2) var<storage, read> curves: array<f32>;
@group(0) @binding(3) var<uniform> p: LutParams;

fn curve(c: u32, x: f32) -> f32 {
    let u = sqrt(clamp(x, 0.0, 1.0)) * f32(p.entries - 1u);
    let i = min(u32(floor(u)), p.entries - 2u);
    let t = u - f32(i);
    let a = curves[c * p.entries + i];
    let b = curves[c * p.entries + i + 1u];
    return a + (b - a) * t;
}

// Round half away from zero, as the CPU's quantiser does for 0..255.
fn q(v: f32) -> u32 {
    return u32(floor(clamp(v, 0.0, 1.0) * 255.0 + 0.5));
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.x + gid.y * p.stride;
    if (i >= p.count) { return; }
    let v = src[i];
    let l = vec3<f32>(dot(p.r0.xyz, v.xyz), dot(p.r1.xyz, v.xyz), dot(p.r2.xyz, v.xyz));
    let c = clamp(l, vec3<f32>(0.0), vec3<f32>(1.0));
    dst[i] = q(curve(0u, c.x)) | (q(curve(1u, c.y)) << 8u) | (q(curve(2u, c.z)) << 16u) | (q(v.w) << 24u);
}
"#;

/// The stage of one transform as GPU tables.
#[derive(Debug, Clone, PartialEq)]
pub struct LutTables {
    matrix: [[f32; 3]; 3],
    curves: Vec<f32>,
}

impl LutTables {
    /// Sample `transform`'s matrix-shaper stage at `(i / (N - 1))^2` for
    /// `N =` [`LUT_ENTRIES`].
    pub fn sample(transform: &DisplayTransform) -> Result<Self, String> {
        let inputs: Vec<f32> = (0..LUT_ENTRIES)
            .map(|i| {
                let u = i as f32 / (LUT_ENTRIES - 1) as f32;
                u * u
            })
            .collect();
        let t = transform
            .stage_tables(&inputs)
            .map_err(|e| format!("sampling the display stage: {e}"))?;
        let mut curves = Vec::with_capacity(3 * LUT_ENTRIES);
        for c in &t.curves {
            curves.extend_from_slice(c);
        }
        Ok(Self {
            matrix: t.matrix,
            curves,
        })
    }
}

/// An RGBA8 frame the lookup table encoded, holding its CPU lease.
#[derive(Debug)]
pub struct LutFrame {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// The encoded bytes.
    pub rgba: Vec<u8>,
    /// GPU bytes requested for the run (exact, leased and returned).
    pub requested_gpu_bytes: u64,
    /// The padding and the pipeline and bind group allowance the device's
    /// overhead model charged for the run, leased with the requested bytes
    /// and returned.
    pub padding_estimate_bytes: u64,
    _lease: MemoryLease,
}

impl AsRef<[u8]> for LutFrame {
    fn as_ref(&self) -> &[u8] {
        &self.rgba
    }
}

impl GpuContext {
    /// Encode `image` through `tables` on the GPU. Public so the kernel's
    /// accuracy can be tested against the CPU transform on any table; display
    /// work goes through [`ArmedDisplayLut::encode`].
    pub fn evaluate_lut(
        &self,
        tables: &LutTables,
        image: &LinearImage,
        governor: &MemoryGovernor,
    ) -> Result<LutFrame, String> {
        let (width, height) = (image.width(), image.height());
        let count = u64::from(width) * u64::from(height);
        let src_bytes = count * 16;
        let dst_bytes = count * 4;
        if src_bytes > self.binding_limit() {
            return Err(format!(
                "the {width} x {height} frame is {src_bytes} bytes, over this device's {} byte storage binding limit",
                self.binding_limit()
            ));
        }
        let curve_bytes = (tables.curves.len() * 4) as u64;
        // Upload staging, source, encoded output, readback, then the curves
        // and parameters, which are mapped at creation without host-write
        // usage, so wgpu stages them.
        let buffers = [
            plain(src_bytes),
            plain(src_bytes),
            plain(dst_bytes),
            plain(dst_bytes),
            staged(curve_bytes),
            staged(256),
        ];
        let (memory, leased) = self.charge(&buffers, LUT_OBJECTS)?;
        let frame_lease = governor
            .try_acquire(MemoryKind::CpuPixels, dst_bytes)
            .map_err(|e| format!("display frame: {e}"))?;
        let gpu_lease = governor
            .try_acquire(MemoryKind::Gpu, leased)
            .map_err(|e| format!("GPU buffers: {e}"))?;
        let (gx, gy, stride) = self.grid(count)?;
        let count32 =
            u32::try_from(count).map_err(|_| format!("{count} pixels exceed a 32-bit index"))?;

        let upload = self.buffer(
            "fotella lut upload",
            src_bytes,
            wgpu::BufferUsages::MAP_WRITE | wgpu::BufferUsages::COPY_SRC,
            true,
        );
        upload
            .slice(..)
            .get_mapped_range_mut()
            .copy_from_slice(bytemuck::cast_slice(image.pixels()));
        upload.unmap();
        let src = self.buffer(
            "fotella lut source",
            src_bytes,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            false,
        );
        let dst = self.buffer(
            "fotella lut output",
            dst_bytes,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            false,
        );
        let readback = self.buffer(
            "fotella lut readback",
            dst_bytes,
            wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            false,
        );
        let curves = self.buffer(
            "fotella lut curves",
            curve_bytes,
            wgpu::BufferUsages::STORAGE,
            true,
        );
        curves
            .slice(..)
            .get_mapped_range_mut()
            .copy_from_slice(bytemuck::cast_slice(&tables.curves));
        curves.unmap();
        let uniform = self.buffer(
            "fotella lut parameters",
            256,
            wgpu::BufferUsages::UNIFORM,
            true,
        );
        {
            let m = tables.matrix;
            let mut block = [0u32; 16];
            block[..4].copy_from_slice(&[count32, LUT_ENTRIES as u32, stride, 0]);
            for (r, row) in m.iter().enumerate() {
                for (c, v) in row.iter().enumerate() {
                    block[4 + r * 4 + c] = v.to_bits();
                }
            }
            uniform.slice(..).get_mapped_range_mut()[..64]
                .copy_from_slice(bytemuck::cast_slice(&block));
        }
        uniform.unmap();

        let layout = self.lut.get_bind_group_layout(0);
        fn entry(binding: u32, buffer: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
            wgpu::BindGroupEntry {
                binding,
                resource: buffer.as_entire_binding(),
            }
        }
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("fotella display lut"),
            layout: &layout,
            entries: &[
                entry(0, &src),
                entry(1, &dst),
                entry(2, &curves),
                entry(3, &uniform),
            ],
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("fotella lut run"),
            });
        encoder.copy_buffer_to_buffer(&upload, 0, &src, 0, src_bytes);
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("display_lut"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.lut);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(gx, gy, 1);
        }
        encoder.copy_buffer_to_buffer(&dst, 0, &readback, 0, dst_bytes);
        self.queue.submit([encoder.finish()]);
        self.logged("display_lut", count);
        self.map_read(&readback)?;
        let mut rgba = Vec::with_capacity(dst_bytes as usize);
        rgba.extend_from_slice(&readback.slice(..).get_mapped_range());
        readback.unmap();
        drop((upload, src, dst, readback, curves, uniform));
        drop(gpu_lease);
        debug_assert_eq!(rgba.capacity() as u64, dst_bytes);
        Ok(LutFrame {
            width,
            height,
            rgba,
            requested_gpu_bytes: memory.requested_bytes,
            padding_estimate_bytes: memory.padding_estimate_bytes,
            _lease: frame_lease,
        })
    }
}

/// The validation patch set, linear Rec.709: a 17-step grey ramp, primaries
/// and secondaries at full and 0.214 drive, everyday colours, a near-black,
/// Display P3 red as a working value, a super-white and a negative.
pub fn validation_patches() -> LinearImage {
    let mut px: Vec<[f32; 4]> = (0..17)
        .map(|i| {
            let v = i as f32 / 16.0;
            [v, v, v, 1.0]
        })
        .collect();
    for drive in [1.0, 0.214] {
        for rgb in [
            [1., 0., 0.],
            [0., 1., 0.],
            [0., 0., 1.],
            [1., 1., 0.],
            [0., 1., 1.],
            [1., 0., 1.],
        ] {
            px.push([rgb[0] * drive, rgb[1] * drive, rgb[2] * drive, 1.0]);
        }
    }
    px.extend([
        [0.6, 0.35, 0.2, 1.0],
        [0.1, 0.3, 0.6, 1.0],
        [0.05, 0.4, 0.08, 1.0],
        [0.0005, 0.0004, 0.0006, 1.0],
        [1.2249, -0.0421, -0.0196, 1.0],
        [1.5, 1.5, 1.5, 1.0],
        [-0.2, 0.5, 0.3, 0.5],
    ]);
    let n = px.len() as u32;
    LinearImage::from_linear_rgba(n, 1, px).expect("the validation patches are finite")
}

/// Largest per-channel difference between two RGBA8 buffers.
pub fn worst_codes(a: &[u8], b: &[u8]) -> u8 {
    a.iter()
        .zip(b)
        .map(|(x, y)| x.abs_diff(*y))
        .max()
        .unwrap_or(0)
}

/// A lookup table armed for display: built from a managed target and
/// validated against that target's CPU transform.
#[derive(Debug)]
pub struct ArmedDisplayLut {
    tables: LutTables,
    worst: u8,
}

impl ArmedDisplayLut {
    /// Arm for `transform`'s live target. An sRGB fallback is refused with
    /// the fallback's reason exactly as the transform carries it; a managed
    /// target is armed only when the GPU table matches the CPU transform on
    /// [`validation_patches`] within [`LUT_TOLERANCE_CODES`].
    pub fn arm(
        transform: &DisplayTransform,
        gpu: &GpuContext,
        governor: &MemoryGovernor,
    ) -> Result<Self, String> {
        match transform.target() {
            DisplayTarget::SrgbFallback { reason } => return Err(reason.clone()),
            DisplayTarget::Profile { .. } => {
                return Err(fotella_image::display::PROFILE_TRANSFORM_IS_NOT_A_DISPLAY.into())
            }
            DisplayTarget::Managed { .. } => {}
        }
        let tables = LutTables::sample(transform)?;
        let patches = validation_patches();
        let cpu = transform
            .encode(governor, &patches)
            .map_err(|e| format!("validating the GPU LUT: {e}"))?;
        let lut = gpu.evaluate_lut(&tables, &patches, governor)?;
        let worst = worst_codes(cpu.rgba(), &lut.rgba);
        if worst > LUT_TOLERANCE_CODES {
            return Err(format!(
                "the GPU LUT missed the CPU transform by {worst} code values on the validation patches \
                 (tolerance {LUT_TOLERANCE_CODES})"
            ));
        }
        Ok(Self { tables, worst })
    }

    /// The worst validation difference, in code values.
    pub fn validated_worst(&self) -> u8 {
        self.worst
    }

    /// Encode `image` for the display.
    pub fn encode(
        &self,
        gpu: &GpuContext,
        image: &LinearImage,
        governor: &MemoryGovernor,
    ) -> Result<LutFrame, String> {
        gpu.evaluate_lut(&self.tables, image, governor)
    }
}
