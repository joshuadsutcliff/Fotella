//! Holds the GPU overhead model against what the driver actually allocates.
//!
//! On calibrated Apple M4 Metal, each fixture creates GPU objects on a fresh
//! device and reads `currentAllocatedSize` before and at the peak (staged
//! buffers stay mapped, so wgpu's staging copies are alive). The strict arm
//! asserts each delta fits the governor's charge under this device's model.
//! Textures are also held by their own `allocatedSize`. Buffers expose no
//! per-resource size through wgpu-hal 27, so the device-wide delta is their
//! only signal. Each case keeps the largest delta over [`REPS`] repetitions;
//! objects are dropped and the device settles deferred releases before the
//! next base is read.
//!
//! Pipelines use their own `allocatedSize`, which the device-wide counter
//! misses once driver pools are warm. Since wgpu 27 gives no Metal pipeline
//! handle, the strict arm builds each production shader on the same device
//! as wgpu-hal (naga MSL with restricted bounds checks, a library, then a
//! compute pipeline state). It compares the larger pipeline size or build
//! delta with the pipeline allowance. Bind groups and layouts use the delta
//! around a wgpu pipeline and sixteen dispatched bind groups, checked against
//! their object allowance.
//!
//! The fixture frames come from the codebase: the gallery's preview, cell,
//! proxy, drag and full edges (`fotella-ui` `PREVIEW_EDGE` 96, `CELL_MAX`
//! 256, `PROXY_MIN_EDGE` 512, `DRAG_EDGE` 768, `FULL_EDGE` 2560), the cost
//! model's largest fitted frame (2048), a sub-granule frame and a 12 MP
//! frame. Pixel runs are charged with one and eight kernels.
//!
//! Other Metal adapters use portable finite charge bounds instead of
//! uncalibrated allocation deltas. The strict selection requires both the
//! Apple M4 adapter name and Metal backend, matching `overhead_model`'s basis.
//! Both arms check production lease/model agreement. The strict counter is
//! process-wide, so this binary holds one
//! test and nothing else allocates while it measures. Print the table with
//! `cargo test -p fotella-gpu --test gpu_memory -- --nocapture`.
//!
//! A missing macOS adapter is a failure, as in `parity.rs`. Off macOS there
//! is no Metal HAL, so the test is ignored with that reason, not counted as
//! passed by `cargo test`.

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
    use fotella_core::backend::{GpuBuffer, GpuObjects, GpuOverheadModel};
    use fotella_core::MemoryGovernor;
    use fotella_gpu::display_lut::LutTables;
    use fotella_gpu::{overhead_model, GpuContext};
    use fotella_image::accel::PixelAccelerator;
    use fotella_image::display::DisplayTransform;
    use fotella_image::LinearImage;
    use metal::objc::runtime::{Object, Sel, BOOL, YES};
    use metal::objc::Message;

    /// Repetitions per case; the largest delta is kept.
    pub const REPS: usize = 3;

    const UPLOAD: wgpu::BufferUsages =
        wgpu::BufferUsages::MAP_WRITE.union(wgpu::BufferUsages::COPY_SRC);
    const STORAGE: wgpu::BufferUsages = wgpu::BufferUsages::STORAGE
        .union(wgpu::BufferUsages::COPY_DST)
        .union(wgpu::BufferUsages::COPY_SRC);
    const READBACK: wgpu::BufferUsages =
        wgpu::BufferUsages::MAP_READ.union(wgpu::BufferUsages::COPY_DST);
    const UNIFORM: wgpu::BufferUsages =
        wgpu::BufferUsages::UNIFORM.union(wgpu::BufferUsages::COPY_DST);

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
            Spec {
                bytes: frame,
                usage: UPLOAD,
                mapped: true,
            },
            Spec {
                bytes: frame,
                usage: STORAGE,
                mapped: false,
            },
            Spec {
                bytes: frame,
                usage: READBACK,
                mapped: false,
            },
            Spec {
                bytes: (256 * kernels).max(256),
                usage: UNIFORM,
                mapped: true,
            },
        ]
    }

    /// `GpuContext::evaluate_lut`'s buffers for a frame.
    fn lut_run(width: u32, height: u32) -> Vec<Spec> {
        let n = u64::from(width) * u64::from(height);
        let read = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
        let write = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC;
        let curves = (3 * fotella_gpu::display_lut::LUT_ENTRIES * 4) as u64;
        vec![
            Spec {
                bytes: n * 16,
                usage: UPLOAD,
                mapped: true,
            },
            Spec {
                bytes: n * 16,
                usage: read,
                mapped: false,
            },
            Spec {
                bytes: n * 4,
                usage: write,
                mapped: false,
            },
            Spec {
                bytes: n * 4,
                usage: READBACK,
                mapped: false,
            },
            Spec {
                bytes: curves,
                usage: wgpu::BufferUsages::STORAGE,
                mapped: true,
            },
            Spec {
                bytes: 256,
                usage: wgpu::BufferUsages::UNIFORM,
                mapped: true,
            },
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
        .unwrap_or_else(|e| {
            panic!("no GPU adapter: {e}: macOS has Metal, so this is a failure, not a skip")
        });
        let info = adapter.get_info();
        let limits = adapter.limits();
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("fotella gpu memory measurement"),
            required_limits: limits,
            ..Default::default()
        }))
        .unwrap_or_else(|e| panic!("the GPU adapter {} refused a device: {e}", info.name));
        Device {
            device,
            queue,
            info,
        }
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
                let size = unsafe {
                    t.as_hal::<wgpu::hal::api::Metal>()
                        .map(|h| h.raw_handle().allocated_size())
                };
                own = own.max(size.expect("a Metal texture"));
                drop(t);
                self.settle();
            }
            (worst, own)
        }
    }

    /// The object's `allocatedSize`, or `None` when it has none.
    fn allocated_size(object: *const Object) -> Option<u64> {
        // SAFETY: `object` is a live Objective-C object borrowed for the
        // call, and `allocatedSize` is sent only when it responds to it.
        unsafe {
            let object = &*object;
            let allocated = Sel::register("allocatedSize");
            let responds: BOOL = object
                .send_message(Sel::register("respondsToSelector:"), (allocated,))
                .expect("respondsToSelector: is answered");
            if responds != YES {
                return None;
            }
            Some(
                object
                    .send_message::<_, u64>(allocated, ())
                    .expect("allocatedSize is answered"),
            )
        }
    }

    /// `wgsl` as wgpu-hal 27's Metal backend writes it for a compute
    /// pipeline with a derived layout: each binding a buffer slot in
    /// declaration order, the runtime-array sizes buffer in the next slot,
    /// bounds checks restricted. Returns the MSL and its entry point.
    fn msl(wgsl: &str) -> (String, String) {
        use wgpu::naga;
        use wgpu::naga::back::msl;
        use wgpu::naga::proc::{BoundsCheckPolicies, BoundsCheckPolicy};
        let module = naga::front::wgsl::parse_str(wgsl).expect("the production WGSL parses");
        let info = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .expect("the production WGSL validates");
        let mut resources = msl::BindingMap::default();
        let mut slot = 0u8;
        for (_, var) in module.global_variables.iter() {
            if let Some(binding) = var.binding {
                let mutable = matches!(
                    var.space,
                    naga::AddressSpace::Storage { access } if access.contains(naga::StorageAccess::STORE)
                );
                resources.insert(
                    binding,
                    msl::BindTarget {
                        buffer: Some(slot),
                        mutable,
                        ..Default::default()
                    },
                );
                slot += 1;
            }
        }
        let entry = module.entry_points[0].name.clone();
        let restrict = BoundsCheckPolicy::Restrict;
        let options = msl::Options {
            lang_version: (2, 4),
            per_entry_point_map: [(
                entry.clone(),
                msl::EntryPointResources {
                    resources,
                    push_constant_buffer: None,
                    sizes_buffer: Some(slot),
                },
            )]
            .into(),
            inline_samplers: Vec::new(),
            spirv_cross_compatibility: false,
            fake_missing_bindings: false,
            bounds_check_policies: BoundsCheckPolicies {
                index: restrict,
                buffer: restrict,
                image_load: restrict,
                binding_array: BoundsCheckPolicy::Unchecked,
            },
            zero_initialize_workgroup_memory: true,
            force_loop_bounding: true,
        };
        let pipeline = msl::PipelineOptions {
            entry_point: Some((naga::ShaderStage::Compute, entry)),
            ..Default::default()
        };
        let (source, translated) =
            msl::write_string(&module, &info, &options, &pipeline).expect("naga writes MSL");
        let name = translated.entry_point_names[0]
            .clone()
            .expect("the entry point translates");
        (source, name)
    }

    /// One production shader's pipeline built straight on Metal.
    struct NativePipeline {
        shader: &'static str,
        /// The largest device delta around a build.
        delta: u64,
        /// The largest pipeline `allocatedSize`.
        own: u64,
        /// The library's `allocatedSize`, if it has one.
        library: Option<u64>,
    }

    /// Build each production shader's compute pipeline [`REPS`] times on
    /// `raw` as wgpu-hal 27 builds it (naga's MSL, a library from source,
    /// a compute pipeline state from its entry point), reading the device
    /// delta around each build and the pipeline's own `allocatedSize`.
    fn native_pipelines(raw: &metal::DeviceRef) -> Vec<NativePipeline> {
        let shaders = [
            ("pixel kernels", fotella_gpu::PIXEL_SHADER),
            ("display lut", fotella_gpu::display_lut::SHADER),
        ];
        shaders
            .into_iter()
            .map(|(shader, wgsl)| {
                let (source, entry) = msl(wgsl);
                let mut reading = NativePipeline {
                    shader,
                    delta: 0,
                    own: 0,
                    library: None,
                };
                for _ in 0..REPS {
                    let base = raw.current_allocated_size();
                    let library = raw
                        .new_library_with_source(&source, &metal::CompileOptions::new())
                        .unwrap_or_else(|e| panic!("Metal refused naga's MSL: {e}\n{source}"));
                    let function = library.get_function(&entry, None).expect("the entry point");
                    let pipeline = raw
                        .new_compute_pipeline_state_with_function(&function)
                        .expect("a compute pipeline");
                    reading.delta = reading
                        .delta
                        .max(raw.current_allocated_size().saturating_sub(base));
                    let state: &metal::ComputePipelineStateRef = &pipeline;
                    let own = allocated_size(state as *const _ as *const Object);
                    reading.own = reading
                        .own
                        .max(own.expect("a compute pipeline state is an MTLAllocation"));
                    let lib: &metal::LibraryRef = &library;
                    if let Some(size) = allocated_size(lib as *const _ as *const Object) {
                        reading.library = Some(reading.library.unwrap_or(0).max(size));
                    }
                }
                reading
            })
            .collect()
    }

    /// Check the estimator's portable contract on devices whose allocation
    /// counters have not been calibrated: each fixture is covered, and its
    /// charge stays under an explicit bound derived from its request and the
    /// model's finite per-buffer and per-object allowances.
    fn assert_portable_charge_bounds(model: GpuOverheadModel) {
        let frames = [
            (16, 16),
            (96, 96),
            (256, 256),
            (512, 512),
            (768, 768),
            (2048, 2048),
            (2560, 1707),
            (4000, 3000),
        ];
        for &(w, h) in &frames {
            for kernels in [1, 8] {
                let specs = pixel_run(w, h, kernels);
                let buffers: Vec<_> = specs.iter().map(|s| s.model()).collect();
                let objects = GpuObjects {
                    pipelines: 1,
                    bind_group_layouts: 1,
                    bind_groups: kernels,
                };
                let memory = model
                    .charge(&buffers, objects)
                    .expect("the bounded pixel fixture charge");
                let bound = memory
                    .requested_bytes
                    .saturating_mul(2)
                    .saturating_add(
                        (buffers.len() as u64)
                            .saturating_mul(2 * (model.granule_bytes + model.small_chunk_bytes)),
                    )
                    .saturating_add(model.objects_charge(objects).unwrap());
                assert!(
                    memory.leased_bytes().unwrap() >= memory.requested_bytes,
                    "pixel {w} x {h}, {kernels} kernels: charge covers request"
                );
                assert!(
                    memory.leased_bytes().unwrap() <= bound,
                    "pixel {w} x {h}, {kernels} kernels: charge is bounded by {bound}"
                );
            }
        }
        for (w, h) in [(96, 96), (768, 768), (2560, 1707)] {
            let specs = lut_run(w, h);
            let buffers: Vec<_> = specs.iter().map(|s| s.model()).collect();
            let memory = model
                .charge(&buffers, GpuObjects::NONE)
                .expect("the bounded LUT fixture charge");
            let bound = memory.requested_bytes.saturating_mul(2).saturating_add(
                (buffers.len() as u64)
                    .saturating_mul(2 * (model.granule_bytes + model.small_chunk_bytes)),
            );
            assert!(
                memory.leased_bytes().unwrap() >= memory.requested_bytes,
                "LUT {w} x {h}: charge covers request"
            );
            assert!(
                memory.leased_bytes().unwrap() <= bound,
                "LUT {w} x {h}: charge is bounded by {bound}"
            );
        }
        for (w, h, format) in [
            (17, 3, wgpu::TextureFormat::Rgba8Unorm),
            (96, 96, wgpu::TextureFormat::Rgba32Float),
            (1025, 1024, wgpu::TextureFormat::Rgba8Unorm),
            (1920, 1080, wgpu::TextureFormat::Rgba16Float),
            (4096, 4096, wgpu::TextureFormat::Rgba8Unorm),
        ] {
            let texel = u64::from(
                format
                    .block_copy_size(None)
                    .expect("an uncompressed format"),
            );
            let requested = u64::from(w) * u64::from(h) * texel;
            let charged = model
                .texture_charge(w, h, texel)
                .expect("the bounded texture fixture charge");
            let padded = u64::from(w + model.texture_tile_texels as u32)
                .saturating_mul(u64::from(h + model.texture_tile_texels as u32))
                .saturating_mul(texel);
            let bound = padded
                .saturating_add(padded / model.texture_metadata_divisor.max(1))
                .saturating_add(model.granule_bytes)
                .saturating_add(model.texture_object_bytes);
            assert!(
                charged >= requested,
                "texture {w} x {h}: charge covers request"
            );
            assert!(
                charged <= bound,
                "texture {w} x {h}: charge is bounded by {bound}"
            );
        }
    }

    pub fn hold() {
        let d = open();
        let model: GpuOverheadModel = overhead_model(&d.info);
        let strict_measurement =
            d.info.backend == wgpu::Backend::Metal && d.info.name == "Apple M4";
        println!(
            "device: {} ({:?}); charged by: {}",
            d.info.name,
            d.info.backend,
            model.basis.words()
        );
        if strict_measurement {
            println!(
                "allocation arm: strict Apple M4 Metal figures; this is the calibrated device"
            );
        } else {
            println!(
                "allocation arm: portable charge bounds; {} has no calibrated Metal allocation figures",
                d.info.name
            );
            assert_portable_charge_bounds(model);
        }

        let frames = [
            (16, 16),
            (96, 96),
            (256, 256),
            (512, 512),
            (768, 768),
            (2048, 2048),
            (2560, 1707),
            (4000, 3000),
        ];
        if strict_measurement {
            // Pipelines first, before any other Metal work, so shader pools are
            // cold and the device delta can include a pool opening.
            let metal_device = metal::Device::system_default().expect("macOS has a Metal device");
            assert_eq!(
                metal_device.name(),
                d.info.name,
                "the pipelines were built on the device wgpu opened"
            );
            let pipelines = native_pipelines(&metal_device);

            let mut failures = Vec::new();
            let mut check = |case: String,
                             requested: u64,
                             measured: u64,
                             own: Option<u64>,
                             charged: u64| {
                let own_words = own
                    .map(|o| format!(", own allocatedSize {o}"))
                    .unwrap_or_default();
                println!(
                    "{case}: requested {requested}, measured {measured}{own_words}, charged {charged}"
                );
                if measured.max(own.unwrap_or(0)) > charged {
                    failures.push(format!(
                    "{case}: measured {measured}{own_words} exceeds the charged {charged} (requested {requested})"
                ));
                }
            };

            let one_pipeline = GpuObjects {
                pipelines: 1,
                ..GpuObjects::NONE
            };
            for p in &pipelines {
                let library = p
                    .library
                    .map_or_else(|| "none".to_string(), |b| b.to_string());
                check(
                    format!(
                        "native {} pipeline (its library's allocatedSize: {library})",
                        p.shader
                    ),
                    0,
                    p.delta,
                    Some(p.own),
                    model.objects_charge(one_pipeline).unwrap(),
                );
            }
            // Warm the device: the first allocations open its pools.
            d.buffers(&pixel_run(96, 96, 1));

            for &(w, h) in &frames {
                for k in [1, 8] {
                    let specs = pixel_run(w, h, k);
                    let models: Vec<_> = specs.iter().map(|s| s.model()).collect();
                    let memory = model.charge(&models, GpuObjects::NONE).unwrap();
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
                let memory = model.charge(&models, GpuObjects::NONE).unwrap();
                check(
                    format!("display lut run {w} x {h}"),
                    memory.requested_bytes,
                    d.buffers(&specs),
                    None,
                    memory.leased_bytes().unwrap(),
                );
            }
            let sizes = [
                4, 256, 4096, 16_380, 16_384, 16_388, 65_540, 147_456, 1_048_580, 69_918_720,
            ];
            for (class, usage, mapped) in [
                ("upload", UPLOAD, true),
                ("storage", STORAGE, false),
                ("staged uniform", UNIFORM, true),
            ] {
                for &bytes in &sizes {
                    let spec = Spec {
                        bytes,
                        usage,
                        mapped,
                    };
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
                let texel = u64::from(
                    format
                        .block_copy_size(None)
                        .expect("an uncompressed format"),
                );
                let (measured, own) = d.texture(w, h, format);
                check(
                    format!("texture {w} x {h} {format:?}"),
                    u64::from(w) * u64::from(h) * texel,
                    measured,
                    Some(own),
                    model.texture_charge(w, h, texel).unwrap(),
                );
            }

            // A wgpu pipeline, its layout, then 16 bind groups dispatched in one
            // submission, sampled after each step, against the allowance those
            // objects are charged. Command buffers are not charged, so the
            // submission's share is held to that allowance too.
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
                let pipeline = d
                    .device
                    .create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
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
            let sixteen = GpuObjects {
                pipelines: 1,
                bind_group_layouts: 1,
                bind_groups: 16,
            };
            check(
                "a pipeline, its layout and 16 bind groups, dispatched".to_string(),
                0,
                objects,
                None,
                model.objects_charge(sixteen).unwrap(),
            );
            drop(storage);
            assert!(
                failures.is_empty(),
                "the charged estimate did not hold:\n{}",
                failures.join("\n")
            );
        }

        // The context charges exactly what this test held, so the model
        // and the production lease cannot drift apart unnoticed.
        let gpu = GpuContext::new().expect("a GPU context");
        assert_eq!(
            *gpu.overhead(),
            model,
            "the context charges this device's model"
        );
        for &(w, h) in &frames {
            for k in [1, 8] {
                let models: Vec<_> = pixel_run(w, h, k as u64)
                    .iter()
                    .map(|s| s.model())
                    .collect();
                let objects = GpuObjects {
                    pipelines: 1,
                    bind_group_layouts: 1,
                    bind_groups: k as u64,
                };
                assert_eq!(
                    gpu.lease_bytes(w, h, k).unwrap(),
                    model
                        .charge(&models, objects)
                        .unwrap()
                        .leased_bytes()
                        .unwrap(),
                    "{w} x {h}, {k} kernels: the run leases the held charge"
                );
            }
        }
        // The display lookup table, driven as production drives it: its
        // lease is the held fixture's charge plus one pipeline, layout and
        // bind group, so the fixture cannot drift from `evaluate_lut`.
        let tables = LutTables::sample(&DisplayTransform::srgb_fallback("memory test")).unwrap();
        for (w, h) in [(96, 96), (768, 768), (2560, 1707)] {
            let image = LinearImage::from_linear_rgba(
                w,
                h,
                vec![[0.5, 0.25, 0.125, 1.0]; (w * h) as usize],
            )
            .unwrap();
            let governor = MemoryGovernor::new(u64::MAX / 2).unwrap();
            let lut = gpu.evaluate_lut(&tables, &image, &governor).unwrap();
            let models: Vec<_> = lut_run(w, h).iter().map(|s| s.model()).collect();
            let held = model
                .charge(
                    &models,
                    GpuObjects {
                        pipelines: 1,
                        bind_group_layouts: 1,
                        bind_groups: 1,
                    },
                )
                .unwrap();
            assert_eq!(
                lut.requested_gpu_bytes, held.requested_bytes,
                "{w} x {h}: the LUT requests the held buffers"
            );
            assert_eq!(
                lut.padding_estimate_bytes, held.padding_estimate_bytes,
                "{w} x {h}: the LUT is charged the held padding and object allowance"
            );
            assert_eq!(
                governor.snapshot().peak_bytes,
                lut.rgba.len() as u64 + held.leased_bytes().unwrap(),
                "{w} x {h}: the governor admitted the frame and the held charge"
            );
        }
    }
}
