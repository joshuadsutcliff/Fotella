//! Holds the GPU overhead model against what the driver actually allocates.
//!
//! For each fixture case the test creates the GPU objects on a fresh device,
//! reads the Metal device's `currentAllocatedSize` before and at the peak
//! (staged buffers still mapped, so wgpu's staging copies are alive), and
//! asserts the delta does not exceed the charge the governor would lease for
//! the same objects under this device's model. Textures are also held by
//! their own `allocatedSize`. Buffers expose no per-resource size through
//! wgpu-hal 27, so the device-wide delta is their only signal. Each case
//! takes the largest delta over [`REPS`] repetitions, and every case drops
//! its objects and waits on the device so wgpu's deferred release lands
//! before the next base is read.
//!
//! The fixture frames come from the codebase: the gallery's preview, cell,
//! proxy, drag and full edges (`fotella-ui` `PREVIEW_EDGE` 96, `CELL_MAX`
//! 256, `PROXY_MIN_EDGE` 512, `DRAG_EDGE` 768, `FULL_EDGE` 2560), the cost
//! model's largest fitted frame (2048), a sub-granule frame and a 12 MP
//! frame. Pixel runs are charged with one and eight kernels.
//!
//! The counter belongs to the process's Metal device, which every wgpu
//! device here shares, so this binary holds one test and nothing else
//! allocates while it measures. Print the table with
//! `cargo test -p fotella-gpu --test gpu_memory -- --nocapture`.
//!
//! On macOS a missing adapter is a failure, not a skip, as in `parity.rs`.
//! Off macOS there is no Metal HAL to read, so the test is ignored with that
//! reason, which `cargo test` lists as ignored, not passed.

#[test]
#[cfg_attr(
    not(target_os = "macos"),
    ignore = "reads allocations through the Metal HAL, which exists only on macOS; nothing was measured"
)]
fn measured_gpu_allocation_stays_within_the_charged_estimate_on_metal() {
    #[cfg(target_os = "macos")]
    metal::hold();
}

#[cfg(target_os = "macos")]
mod metal {
    use fotella_core::backend::{GpuBuffer, GpuOverheadModel};
    use fotella_gpu::{overhead_model, GpuContext};
    use fotella_image::accel::PixelAccelerator;

    /// Repetitions per case; the largest delta is kept.
    pub const REPS: usize = 3;

    const UPLOAD: wgpu::BufferUsages = wgpu::BufferUsages::MAP_WRITE.union(wgpu::BufferUsages::COPY_SRC);
    const STORAGE: wgpu::BufferUsages = wgpu::BufferUsages::STORAGE
        .union(wgpu::BufferUsages::COPY_DST)
        .union(wgpu::BufferUsages::COPY_SRC);
    const READBACK: wgpu::BufferUsages = wgpu::BufferUsages::MAP_READ.union(wgpu::BufferUsages::COPY_DST);
    const UNIFORM: wgpu::BufferUsages = wgpu::BufferUsages::UNIFORM.union(wgpu::BufferUsages::COPY_DST);

    /// One buffer as production creates it.
    #[derive(Clone, Copy)]
    struct Spec {
        bytes: u64,
        usage: wgpu::BufferUsages,
        mapped: bool,
    }

    impl Spec {
        /// The model's view: staged when mapped at creation without
        /// host-write usage.
        fn model(self) -> GpuBuffer {
            GpuBuffer {
                bytes: self.bytes,
                staged: self.mapped && !self.usage.contains(wgpu::BufferUsages::MAP_WRITE),
            }
        }
    }

    /// `GpuContext::run`'s buffers for a frame and kernel count.
    fn pixel_run(width: u32, height: u32, kernels: u64) -> Vec<Spec> {
        let frame = u64::from(width) * u64::from(height) * 16;
        vec![
            Spec { bytes: frame, usage: UPLOAD, mapped: true },
            Spec { bytes: frame, usage: STORAGE, mapped: false },
            Spec { bytes: frame, usage: READBACK, mapped: false },
            Spec { bytes: (256 * kernels).max(256), usage: UNIFORM, mapped: true },
        ]
    }

    /// `GpuContext::evaluate_lut`'s buffers for a frame.
    fn lut_run(width: u32, height: u32) -> Vec<Spec> {
        let n = u64::from(width) * u64::from(height);
        let read = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
        let write = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC;
        let curves = (3 * fotella_gpu::display_lut::LUT_ENTRIES * 4) as u64;
        vec![
            Spec { bytes: n * 16, usage: UPLOAD, mapped: true },
            Spec { bytes: n * 16, usage: read, mapped: false },
            Spec { bytes: n * 4, usage: write, mapped: false },
            Spec { bytes: n * 4, usage: READBACK, mapped: false },
            Spec { bytes: curves, usage: wgpu::BufferUsages::STORAGE, mapped: true },
            Spec { bytes: 256, usage: wgpu::BufferUsages::UNIFORM, mapped: true },
        ]
    }

    struct Device {
        device: wgpu::Device,
        queue: wgpu::Queue,
        info: wgpu::AdapterInfo,
    }

    fn open() -> Device {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::default());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
        }))
        .unwrap_or_else(|e| panic!("no GPU adapter: {e}: macOS has Metal, so this is a failure, not a skip"));
        let info = adapter.get_info();
        let limits = adapter.limits();
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("fotella gpu memory measurement"),
            required_limits: limits,
            ..Default::default()
        }))
        .unwrap_or_else(|e| panic!("the GPU adapter {} refused a device: {e}", info.name));
        Device { device, queue, info }
    }

    impl Device {
        /// The Metal device's allocated bytes, across the process.
        fn allocated(&self) -> u64 {
            // SAFETY: the guard is only read through, never used to destroy
            // or reconfigure the device, and is dropped before returning.
            let hal = unsafe { self.device.as_hal::<wgpu::hal::api::Metal>() }
                .unwrap_or_else(|| panic!("{} is not a Metal device", self.info.name));
            let raw = hal.raw_device().lock();
            raw.current_allocated_size()
        }

        /// Wait until every submission and deferred release has landed.
        fn settle(&self) {
            self.queue.submit([]);
            self.device
                .poll(wgpu::PollType::wait_indefinitely())
                .expect("waiting for the GPU");
        }

        /// The largest allocation delta over [`REPS`] creations of `specs`.
        fn buffers(&self, specs: &[Spec]) -> u64 {
            let mut worst = 0;
            for _ in 0..REPS {
                self.settle();
                let base = self.allocated();
                let made: Vec<_> = specs
                    .iter()
                    .map(|s| {
                        self.device.create_buffer(&wgpu::BufferDescriptor {
                            label: Some("fotella measurement"),
                            size: s.bytes,
                            usage: s.usage,
                            mapped_at_creation: s.mapped,
                        })
                    })
                    .collect();
                let peak = self.allocated();
                for (b, s) in made.iter().zip(specs) {
                    if s.mapped {
                        b.unmap();
                    }
                }
                self.settle();
                worst = worst.max(peak.max(self.allocated()).saturating_sub(base));
                drop(made);
                self.settle();
            }
            worst
        }

        /// The largest allocation delta over [`REPS`] creations of a texture,
        /// and the texture's own `allocatedSize`.
        fn texture(&self, width: u32, height: u32, format: wgpu::TextureFormat) -> (u64, u64) {
            let (mut worst, mut own) = (0, 0);
            for _ in 0..REPS {
                self.settle();
                let base = self.allocated();
                let t = self.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("fotella measurement"),
                    size: wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                });
                worst = worst.max(self.allocated().saturating_sub(base));
                // SAFETY: the raw texture is only read, and the guard is
                // dropped before the texture is.
                let size = unsafe { t.as_hal::<wgpu::hal::api::Metal>().map(|h| h.raw_handle().allocated_size()) };
                own = own.max(size.expect("a Metal texture"));
                drop(t);
                self.settle();
            }
            (worst, own)
        }
    }

    pub fn hold() {
        let d = open();
        let model: GpuOverheadModel = overhead_model(&d.info);
        println!("device: {} ({:?}); charged by: {}", d.info.name, d.info.backend, model.basis.words());
        // Warm the device: the first allocations open its pools.
        d.buffers(&pixel_run(96, 96, 1));

        let mut failures = Vec::new();
        let mut check = |case: String, requested: u64, measured: u64, own: Option<u64>, charged: u64| {
            let own_words = own.map(|o| format!(", own allocatedSize {o}")).unwrap_or_default();
            println!("{case}: requested {requested}, measured {measured}{own_words}, charged {charged}");
            if measured.max(own.unwrap_or(0)) > charged {
                failures.push(format!(
                    "{case}: measured {measured}{own_words} exceeds the charged {charged} (requested {requested})"
                ));
            }
        };

        let frames = [(16, 16), (96, 96), (256, 256), (512, 512), (768, 768), (2048, 2048), (2560, 1707), (4000, 3000)];
        for &(w, h) in &frames {
            for k in [1, 8] {
                let specs = pixel_run(w, h, k);
                let models: Vec<_> = specs.iter().map(|s| s.model()).collect();
                let memory = model.charge(&models).unwrap();
                check(
                    format!("pixel run {w} x {h}, {k} kernels"),
                    memory.requested_bytes,
                    d.buffers(&specs),
                    None,
                    memory.leased_bytes().unwrap(),
                );
            }
        }
        for (w, h) in [(96, 96), (768, 768), (2560, 1707)] {
            let specs = lut_run(w, h);
            let models: Vec<_> = specs.iter().map(|s| s.model()).collect();
            let memory = model.charge(&models).unwrap();
            check(
                format!("display lut run {w} x {h}"),
                memory.requested_bytes,
                d.buffers(&specs),
                None,
                memory.leased_bytes().unwrap(),
            );
        }
        let sizes = [4, 256, 4096, 16_380, 16_384, 16_388, 65_540, 147_456, 1_048_580, 69_918_720];
        for (class, usage, mapped) in [("upload", UPLOAD, true), ("storage", STORAGE, false), ("staged uniform", UNIFORM, true)] {
            for &bytes in &sizes {
                let spec = Spec { bytes, usage, mapped };
                check(
                    format!("one {class} buffer"),
                    bytes,
                    d.buffers(&[spec]),
                    None,
                    model.buffer_charge(spec.model()).unwrap(),
                );
            }
        }
        let textures = [
            (17, 3, wgpu::TextureFormat::Rgba8Unorm),
            (96, 96, wgpu::TextureFormat::Rgba8Unorm),
            (96, 96, wgpu::TextureFormat::Rgba32Float),
            (256, 256, wgpu::TextureFormat::Rgba8Unorm),
            (1000, 1000, wgpu::TextureFormat::Rgba8Unorm),
            (1025, 1024, wgpu::TextureFormat::Rgba8Unorm),
            (1920, 1080, wgpu::TextureFormat::Rgba16Float),
            (2560, 1600, wgpu::TextureFormat::Rgba8Unorm),
            (2560, 1707, wgpu::TextureFormat::Rgba8Unorm),
            (2048, 2048, wgpu::TextureFormat::Rgba32Float),
            (4096, 4096, wgpu::TextureFormat::Rgba8Unorm),
            (6000, 4000, wgpu::TextureFormat::Rgba8Unorm),
        ];
        for (w, h, format) in textures {
            let texel = u64::from(format.block_copy_size(None).expect("an uncompressed format"));
            let (measured, own) = d.texture(w, h, format);
            check(
                format!("texture {w} x {h} {format:?}"),
                u64::from(w) * u64::from(h) * texel,
                measured,
                Some(own),
                model.texture_charge(w, h, texel).unwrap(),
            );
        }

        // Pipelines, bind groups and command buffers are charged nothing, so
        // they are held to zero: a pipeline, then 16 bind groups dispatched
        // in one submission, sampled after each step.
        let storage = d.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fotella measurement"),
            size: 1 << 20,
            usage: STORAGE,
            mapped_at_creation: false,
        });
        let module = d.device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("fotella measurement"),
            source: wgpu::ShaderSource::Wgsl(
                "@group(0) @binding(0) var<storage, read_write> px: array<f32>;
                 @compute @workgroup_size(64) fn main(@builtin(global_invocation_id) g: vec3<u32>) { px[g.x] = 1.0; }"
                    .into(),
            ),
        });
        let mut objects = 0;
        for _ in 0..REPS {
            d.settle();
            let base = d.allocated();
            let mut worst = 0;
            let pipeline = d.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("fotella measurement"),
                layout: None,
                module: &module,
                entry_point: Some("main"),
                compilation_options: Default::default(),
                cache: None,
            });
            worst = worst.max(d.allocated().saturating_sub(base));
            let layout = pipeline.get_bind_group_layout(0);
            let groups: Vec<_> = (0..16)
                .map(|_| {
                    d.device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("fotella measurement"),
                        layout: &layout,
                        entries: &[wgpu::BindGroupEntry {
                            binding: 0,
                            resource: storage.as_entire_binding(),
                        }],
                    })
                })
                .collect();
            worst = worst.max(d.allocated().saturating_sub(base));
            let mut encoder = d.device.create_command_encoder(&Default::default());
            for g in &groups {
                let mut pass = encoder.begin_compute_pass(&Default::default());
                pass.set_pipeline(&pipeline);
                pass.set_bind_group(0, g, &[]);
                pass.dispatch_workgroups(16, 1, 1);
            }
            let commands = encoder.finish();
            worst = worst.max(d.allocated().saturating_sub(base));
            d.queue.submit([commands]);
            worst = worst.max(d.allocated().saturating_sub(base));
            d.settle();
            objects = objects.max(worst.max(d.allocated().saturating_sub(base)));
            drop((groups, pipeline));
            d.settle();
        }
        check("a pipeline and 16 bind groups, dispatched".to_string(), 0, objects, None, 0);
        drop(storage);

        // The context charges exactly what this test held, so the model
        // and the production lease cannot drift apart unnoticed.
        let gpu = GpuContext::new().expect("a GPU context");
        assert_eq!(*gpu.overhead(), model, "the context charges this device's model");
        for &(w, h) in &frames {
            for k in [1, 8] {
                let models: Vec<_> = pixel_run(w, h, k as u64).iter().map(|s| s.model()).collect();
                assert_eq!(
                    gpu.lease_bytes(w, h, k).unwrap(),
                    model.charge(&models).unwrap().leased_bytes().unwrap(),
                    "{w} x {h}, {k} kernels: the run leases the held charge"
                );
            }
        }
        assert!(failures.is_empty(), "the charged estimate did not hold:\n{}", failures.join("\n"));
    }
}
