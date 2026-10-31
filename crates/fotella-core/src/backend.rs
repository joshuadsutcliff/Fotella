//! Render-node declarations and the record of what each node ran on.
//!
//! Every render node declares the backends it has, its precision, whether it
//! tiles and with what halo, its scratch and its determinism class. The
//! executor appends one [`ExecutedNode`] per node it runs, saying which
//! backend ran it and, when that is not the backend the request preferred,
//! why. The settings panel's backend rows are [`BackendRecord::rows`], so the
//! report is whatever the executor recorded, never a table compiled into the
//! UI.

use crate::{ComputeBackend, MemoryError};

/// A backend a node can be declared to support.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    /// The canonical CPU kernels.
    Cpu,
    /// A wgpu compute kernel.
    Gpu,
}

/// The backend that actually ran a node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ran {
    /// The CPU kernel, on a preview or display path.
    Cpu,
    /// The CPU kernel on the canonical export path, which ignores the
    /// preference in year one.
    CpuCanonical,
    /// A GPU compute kernel.
    Gpu,
    /// The display transform through its validated GPU lookup table.
    GpuLut,
}

impl Ran {
    /// The word the report uses.
    pub fn label(self) -> &'static str {
        match self {
            Ran::Cpu => "CPU",
            Ran::CpuCanonical => "CPU canonical",
            Ran::Gpu => "GPU",
            Ran::GpuLut => "GPU LUT",
        }
    }

    /// Whether a GPU ran the node.
    pub fn is_gpu(self) -> bool {
        matches!(self, Ran::Gpu | Ran::GpuLut)
    }
}

/// The numeric form a node computes in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Precision {
    /// Render version 1: sRGB-encoded 8-bit bytes.
    SrgbU8,
    /// Render version 2: linear Rec.709 `f32` RGBA.
    LinearF32,
    /// Decoder output in the source's own depth.
    Source,
    /// Encoded output bytes.
    Encoded,
}

/// Whether a node runs tile by tile, and the halo it reads around a tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tiling {
    /// Runs on tiles; `halo` pixels beyond each tile edge are read.
    Tiles {
        /// Halo in pixels; zero for pixel-local work.
        halo: u32,
    },
    /// Needs the whole frame (or runs before any tile exists).
    WholeFrame,
}

/// How reproducible a node's output is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Determinism {
    /// The same input gives the same bits on every run and machine with the
    /// same CPU arithmetic.
    BitExact,
    /// GPU arithmetic: the same bits on one device and driver, within a
    /// stated tolerance of the CPU reference across devices.
    WithinCodes {
        /// Largest difference from the CPU reference after 8-bit encoding.
        codes: u8,
    },
}

/// What one render node declares about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeDecl {
    /// The node's name in the report, for example `Exposure`.
    pub name: &'static str,
    /// The backends with an implementation in this build.
    pub backends: &'static [Backend],
    /// Why there is no GPU implementation, when there is none; the report
    /// carries this as the fallback reason under a GPU or Automatic request.
    pub no_gpu: Option<&'static str>,
    /// The numeric form.
    pub precision: Precision,
    /// Tiling and halo.
    pub tiling: Tiling,
    /// Scratch bytes per pixel beyond the node's input frame.
    pub scratch_bytes_per_pixel: u64,
    /// Fixed scratch bytes independent of the frame size.
    pub fixed_scratch_bytes: u64,
    /// Determinism class of the CPU implementation.
    pub determinism: Determinism,
    /// Determinism class of the GPU implementation, when there is one.
    pub gpu_determinism: Option<Determinism>,
}

impl NodeDecl {
    /// Whether the node has a GPU implementation in this build.
    pub fn has_gpu(&self) -> bool {
        self.backends.contains(&Backend::Gpu)
    }
}

/// Where in the job a node ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeStage {
    /// Decoding the source.
    Decode,
    /// An interactive preview render.
    Preview,
    /// Encoding for the display.
    Display,
    /// An operation in the full-resolution export.
    Export,
    /// The export's output transform and encode.
    Encode,
}

impl NodeStage {
    fn word(self) -> &'static str {
        match self {
            NodeStage::Decode | NodeStage::Display | NodeStage::Encode => "",
            NodeStage::Preview => " preview",
            NodeStage::Export => " export",
        }
    }

    /// Whether the node is part of the export, which runs the canonical CPU
    /// kernels whatever the preference in year one.
    pub fn is_export(self) -> bool {
        matches!(self, NodeStage::Export | NodeStage::Encode)
    }
}

/// GPU memory a node used. Both terms were leased together from the
/// governor as [`crate::MemoryKind::Gpu`] before the buffers were created,
/// so the governor admits requested bytes plus padding, never requested
/// bytes alone. The requested bytes are exact. The padding is the
/// [`GpuOverheadModel`]'s charge: on one device (Apple M4, Metal, wgpu
/// 27.0.1) it covers every reading taken on the fixture set, and on any
/// other it is an estimate. It counts device memory only; CPU memory the
/// driver allocates for the same objects is outside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GpuMemory {
    /// Requested buffer bytes, exact and leased.
    pub requested_bytes: u64,
    /// Driver padding over the requested bytes plus the pipeline and bind
    /// group object allowance, charged by the overhead model and leased
    /// with them.
    pub padding_estimate_bytes: u64,
}

impl GpuMemory {
    /// The bytes the lease holds: requested plus padding.
    pub fn leased_bytes(&self) -> Result<u64, MemoryError> {
        self.requested_bytes
            .checked_add(self.padding_estimate_bytes)
            .ok_or(MemoryError::ArithmeticOverflow {
                context: "GPU requested bytes plus padding",
            })
    }
}

/// Where a [`GpuOverheadModel`]'s figures came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverheadBasis {
    /// Measured on the named device, driver and wgpu version, and covering
    /// what was measured there only.
    Measured(&'static str),
    /// Not measured on this device: an estimate, and what it rests on.
    Estimate(&'static str),
}

impl OverheadBasis {
    /// In words, for the report.
    pub fn words(&self) -> String {
        match self {
            OverheadBasis::Measured(on) => format!("measured on {on}"),
            OverheadBasis::Estimate(why) => format!("an estimate: {why}"),
        }
    }
}

/// One GPU buffer a lease covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpuBuffer {
    /// Bytes requested from the driver.
    pub bytes: u64,
    /// Created mapped without host-write usage, so wgpu stages it through a
    /// second buffer of the same size until it is unmapped and submitted.
    pub staged: bool,
}

/// The wgpu objects a GPU run holds besides its buffers, each charged its
/// model's per-object allowance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GpuObjects {
    /// Compute pipelines the run dispatches on.
    pub pipelines: u64,
    /// Bind group layouts the run creates.
    pub bind_group_layouts: u64,
    /// Bind groups the run creates.
    pub bind_groups: u64,
}

impl GpuObjects {
    /// No objects: a charge for buffers alone.
    pub const NONE: GpuObjects = GpuObjects {
        pipelines: 0,
        bind_group_layouts: 0,
        bind_groups: 0,
    };
}

/// The padding and object memory the governor charges on top of the
/// requested bytes of a GPU allocation. The charge is the allocation's peak,
/// while a staged buffer's copy is alive, because admission gates the
/// moment of allocation.
///
/// A buffer under one granule is charged a whole small-allocation chunk:
/// the driver suballocates such buffers and a lone one can open a fresh
/// chunk. A buffer of a granule or more is charged its size rounded up to
/// the granule. A staged buffer is charged twice. A texture is charged its
/// texel bytes with each edge rounded up to the tile, plus a metadata term
/// of the padded bytes over the divisor, rounded up to the granule, plus the
/// per-texture object term. Each compute pipeline, bind group layout and
/// bind group a run holds is charged its per-object allowance
/// ([`GpuObjects`]). Command buffers are not charged. Only device memory is
/// modelled; CPU memory the driver allocates for these objects is not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpuOverheadModel {
    /// Where the figures came from.
    pub basis: OverheadBasis,
    /// The step every allocation of a granule or more is rounded up to.
    pub granule_bytes: u64,
    /// The charge for a buffer under one granule.
    pub small_chunk_bytes: u64,
    /// The texel edge a texture's width and height are rounded up to.
    pub texture_tile_texels: u64,
    /// A texture's metadata term is its padded bytes over this.
    pub texture_metadata_divisor: u64,
    /// The per-texture object term.
    pub texture_object_bytes: u64,
    /// The allowance for one compute pipeline.
    pub pipeline_object_bytes: u64,
    /// The allowance for one bind group layout.
    pub bind_group_layout_object_bytes: u64,
    /// The allowance for one bind group.
    pub bind_group_object_bytes: u64,
}

impl GpuOverheadModel {
    fn round_up(&self, bytes: u64) -> Result<u64, MemoryError> {
        bytes
            .div_ceil(self.granule_bytes.max(1))
            .checked_mul(self.granule_bytes.max(1))
            .ok_or(MemoryError::ArithmeticOverflow {
                context: "GPU allocation rounded to the granule",
            })
    }

    /// The bytes one buffer is charged, its requested bytes included.
    pub fn buffer_charge(&self, buffer: GpuBuffer) -> Result<u64, MemoryError> {
        let one = if buffer.bytes < self.granule_bytes {
            self.small_chunk_bytes.max(buffer.bytes)
        } else {
            self.round_up(buffer.bytes)?
        };
        let copies = if buffer.staged { 2 } else { 1 };
        one.checked_mul(copies)
            .ok_or(MemoryError::ArithmeticOverflow {
                context: "GPU staged buffer charge",
            })
    }

    /// The bytes `objects` are charged: each object's allowance.
    pub fn objects_charge(&self, objects: GpuObjects) -> Result<u64, MemoryError> {
        [
            (objects.pipelines, self.pipeline_object_bytes),
            (
                objects.bind_group_layouts,
                self.bind_group_layout_object_bytes,
            ),
            (objects.bind_groups, self.bind_group_object_bytes),
        ]
        .into_iter()
        .try_fold(0u64, |sum, (count, each)| {
            count.checked_mul(each).and_then(|t| sum.checked_add(t))
        })
        .ok_or(MemoryError::ArithmeticOverflow {
            context: "GPU object charges",
        })
    }

    /// What a lease of `buffers` and `objects` holds: the buffers' requested
    /// bytes, and the padding and object allowance the model charges over
    /// them.
    pub fn charge(
        &self,
        buffers: &[GpuBuffer],
        objects: GpuObjects,
    ) -> Result<GpuMemory, MemoryError> {
        let overflow = MemoryError::ArithmeticOverflow {
            context: "GPU buffer charges",
        };
        let mut requested = 0u64;
        let mut charged = self.objects_charge(objects)?;
        for &b in buffers {
            requested = requested.checked_add(b.bytes).ok_or(overflow.clone())?;
            charged = charged
                .checked_add(self.buffer_charge(b)?)
                .ok_or(overflow.clone())?;
        }
        Ok(GpuMemory {
            requested_bytes: requested,
            padding_estimate_bytes: charged.saturating_sub(requested),
        })
    }

    /// The bytes one 2D texture of `width` by `height` texels at
    /// `bytes_per_texel` is charged, its texel bytes included.
    pub fn texture_charge(
        &self,
        width: u32,
        height: u32,
        bytes_per_texel: u64,
    ) -> Result<u64, MemoryError> {
        let overflow = MemoryError::ArithmeticOverflow {
            context: "GPU texture charge",
        };
        let tile = self.texture_tile_texels.max(1);
        let edge = |e: u32| u64::from(e).div_ceil(tile).checked_mul(tile);
        let padded = edge(width)
            .and_then(|w| edge(height).and_then(|h| w.checked_mul(h)))
            .and_then(|n| n.checked_mul(bytes_per_texel))
            .ok_or(overflow.clone())?;
        let with_metadata = padded
            .checked_add(padded / self.texture_metadata_divisor.max(1))
            .ok_or(overflow.clone())?;
        self.round_up(with_metadata)?
            .checked_add(self.texture_object_bytes)
            .ok_or(overflow)
    }
}

/// One node as it executed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutedNode {
    /// The node's declaration.
    pub decl: NodeDecl,
    /// Where it ran.
    pub stage: NodeStage,
    /// The backend the settings asked for.
    pub requested: ComputeBackend,
    /// The backend that ran it.
    pub ran: Ran,
    /// Words after the backend, such as ` to sRGB` or `, matrix-shaper`.
    pub detail: String,
    /// Why the node did not run on the backend the request preferred.
    pub reason: Option<String>,
    /// GPU memory, when a GPU ran it.
    pub gpu: Option<GpuMemory>,
}

impl ExecutedNode {
    /// A node that ran on `ran` with no fallback.
    pub fn new(decl: NodeDecl, stage: NodeStage, requested: ComputeBackend, ran: Ran) -> Self {
        Self {
            decl,
            stage,
            requested,
            ran,
            detail: String::new(),
            reason: None,
            gpu: None,
        }
    }

    /// The same node with a fallback reason.
    pub fn because(mut self, reason: impl Into<String>) -> Self {
        self.reason = Some(reason.into());
        self
    }

    /// The node's label, `Exposure preview` or `Display transform`.
    pub fn label(&self) -> String {
        format!("{}{}", self.decl.name, self.stage.word())
    }

    /// The report row: `Exposure preview: GPU`, or
    /// `Text preview: CPU (fallback: ...)`.
    pub fn row(&self) -> String {
        let mut row = format!("{}: {}{}", self.label(), self.ran.label(), self.detail);
        if let Some(reason) = &self.reason {
            row.push_str(&format!(" (fallback: {reason})"));
        }
        row
    }

    /// Whether the request preferred a GPU for this node and a CPU ran it.
    /// Such a row must carry its reason.
    pub fn is_fallback(&self) -> bool {
        self.requested != ComputeBackend::Cpu && !self.ran.is_gpu()
    }
}

/// Where a record's nodes came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Provenance {
    /// Appended by the executor as each node ran.
    #[default]
    Executed,
    /// Rebuilt from a version 1 stack after the byte renderer ran. The byte
    /// kernels emit no record, so these rows say what the stack holds, not
    /// what an instrumented executor observed.
    RebuiltFromV1Stack,
}

/// The line a record rebuilt from a version 1 stack leads its rows with.
pub const REBUILT_FROM_V1_STACK: &str =
    "Rows below: render version 1, rebuilt from the stack after the byte \
     renderer ran; the byte kernels emit no record and the version 2 executor did not run";

/// The nodes of one job, in execution order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BackendRecord {
    /// One entry per executed node.
    pub nodes: Vec<ExecutedNode>,
    /// Whether the executor appended the nodes or they were rebuilt.
    pub provenance: Provenance,
    /// The identifier the version 2 executor assigned to the run that
    /// appended these nodes. `None` for a record nothing executed, such as
    /// one rebuilt from a version 1 stack.
    pub run: Option<u64>,
}

impl BackendRecord {
    /// Append a node.
    pub fn push(&mut self, node: ExecutedNode) {
        self.nodes.push(node);
    }

    /// The report rows, one per node, in execution order. A record rebuilt
    /// from a version 1 stack leads with [`REBUILT_FROM_V1_STACK`].
    pub fn rows(&self) -> Vec<String> {
        let lead = (self.provenance == Provenance::RebuiltFromV1Stack)
            .then(|| REBUILT_FROM_V1_STACK.to_string());
        lead.into_iter()
            .chain(self.nodes.iter().map(ExecutedNode::row))
            .collect()
    }

    /// The record's own consistency: a fallback row has a reason, a GPU row
    /// belongs to a node that declares a GPU backend and carries its GPU
    /// memory, and a CPU-requested job ran nothing on a GPU.
    pub fn check(&self) -> Result<(), String> {
        for n in &self.nodes {
            if n.is_fallback() && n.reason.as_deref().is_none_or(str::is_empty) {
                return Err(format!("`{}` fell back without a reason", n.row()));
            }
            if n.ran.is_gpu() {
                if !n.decl.has_gpu() {
                    return Err(format!("`{}` ran on a GPU it does not declare", n.row()));
                }
                if n.gpu.is_none() {
                    return Err(format!(
                        "`{}` ran on a GPU with no GPU memory recorded",
                        n.row()
                    ));
                }
                if n.requested == ComputeBackend::Cpu {
                    return Err(format!("`{}` ran on a GPU under a CPU request", n.row()));
                }
            }
        }
        Ok(())
    }

    /// GPU bytes across the record: requested (exact) and padding (the
    /// overhead model's charge), both leased.
    pub fn gpu_memory(&self) -> GpuMemory {
        self.nodes
            .iter()
            .filter_map(|n| n.gpu)
            .fold(GpuMemory::default(), |a, g| GpuMemory {
                requested_bytes: a.requested_bytes + g.requested_bytes,
                padding_estimate_bytes: a.padding_estimate_bytes + g.padding_estimate_bytes,
            })
    }
}

/// The `Automatic` policy's cost model: a GPU run of `k` pixel-local kernels
/// over `n` pixels is predicted to win when its fixed cost, the upload and
/// readback of `n * 16` bytes each way and its per-pixel cost come in under
/// the CPU's per-pixel cost.
///
/// The figures are estimates measured on one machine
/// (`fotella-gpu`'s `measure_cost_model` test prints them); they are not a
/// calibration of the machine the app runs on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CostModel {
    /// Name of the machine the figures came from.
    pub measured_on: &'static str,
    /// CPU nanoseconds per pixel per pixel-local kernel.
    pub cpu_ns_per_pixel_kernel: f64,
    /// GPU fixed cost per run in nanoseconds: buffer creation, submit, wait.
    pub gpu_fixed_ns: f64,
    /// Nanoseconds per byte moved to or from the GPU.
    pub transfer_ns_per_byte: f64,
    /// GPU nanoseconds per pixel per kernel.
    pub gpu_ns_per_pixel_kernel: f64,
}

/// A prediction the `Automatic` policy acted on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Prediction {
    /// Predicted CPU time in nanoseconds.
    pub cpu_ns: f64,
    /// Predicted GPU time in nanoseconds, transfer included.
    pub gpu_ns: f64,
    /// Bytes moved each way.
    pub transfer_bytes: u64,
}

impl Prediction {
    /// Whether the GPU is predicted to win.
    pub fn gpu_wins(&self) -> bool {
        self.gpu_ns < self.cpu_ns
    }

    /// In words, for the report.
    pub fn words(&self) -> String {
        format!(
            "predicted CPU {:.2} ms against GPU {:.2} ms including {} bytes each way",
            self.cpu_ns / 1e6,
            self.gpu_ns / 1e6,
            self.transfer_bytes
        )
    }
}

impl CostModel {
    /// Predict a run of `kernels` pixel-local kernels over `pixels` pixels.
    pub fn predict(&self, pixels: u64, kernels: usize) -> Prediction {
        let n = pixels as f64;
        let k = kernels as f64;
        let transfer_bytes = pixels.saturating_mul(16);
        Prediction {
            cpu_ns: n * k * self.cpu_ns_per_pixel_kernel,
            gpu_ns: self.gpu_fixed_ns
                + 2.0 * transfer_bytes as f64 * self.transfer_ns_per_byte
                + n * k * self.gpu_ns_per_pixel_kernel,
            transfer_bytes,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GPU_NODE: NodeDecl = NodeDecl {
        name: "Exposure",
        backends: &[Backend::Cpu, Backend::Gpu],
        no_gpu: None,
        precision: Precision::LinearF32,
        tiling: Tiling::Tiles { halo: 0 },
        scratch_bytes_per_pixel: 0,
        fixed_scratch_bytes: 0,
        determinism: Determinism::BitExact,
        gpu_determinism: Some(Determinism::WithinCodes { codes: 1 }),
    };

    #[test]
    fn rows_name_the_backend_and_the_reason() {
        let gpu = ExecutedNode {
            gpu: Some(GpuMemory {
                requested_bytes: 48,
                padding_estimate_bytes: 0,
            }),
            ..ExecutedNode::new(GPU_NODE, NodeStage::Preview, ComputeBackend::Gpu, Ran::Gpu)
        };
        assert_eq!(gpu.row(), "Exposure preview: GPU");
        let cpu = ExecutedNode::new(
            GPU_NODE,
            NodeStage::Export,
            ComputeBackend::Gpu,
            Ran::CpuCanonical,
        )
        .because("export ignores the backend preference in year one");
        assert_eq!(
            cpu.row(),
            "Exposure export: CPU canonical (fallback: export ignores the backend preference in year one)"
        );
        let record = BackendRecord {
            nodes: vec![gpu, cpu],
            ..Default::default()
        };
        record.check().unwrap();
        assert_eq!(record.gpu_memory().requested_bytes, 48);
        assert_eq!(
            record.rows().len(),
            2,
            "an executed record has no lead line"
        );
        let rebuilt = BackendRecord {
            provenance: Provenance::RebuiltFromV1Stack,
            ..record
        };
        assert_eq!(rebuilt.rows()[0], REBUILT_FROM_V1_STACK);
        assert_eq!(rebuilt.rows().len(), 3);
    }

    #[test]
    fn a_fallback_without_a_reason_fails_the_check() {
        let record = BackendRecord {
            nodes: vec![ExecutedNode::new(
                GPU_NODE,
                NodeStage::Preview,
                ComputeBackend::Auto,
                Ran::Cpu,
            )],
            ..Default::default()
        };
        assert!(record.check().unwrap_err().contains("without a reason"));
        let cpu_request = BackendRecord {
            nodes: vec![ExecutedNode::new(
                GPU_NODE,
                NodeStage::Preview,
                ComputeBackend::Cpu,
                Ran::Cpu,
            )],
            ..Default::default()
        };
        cpu_request.check().unwrap();
    }

    const OVERHEAD: GpuOverheadModel = GpuOverheadModel {
        basis: OverheadBasis::Estimate("test"),
        granule_bytes: 16 * 1024,
        small_chunk_bytes: 128 * 1024,
        texture_tile_texels: 64,
        texture_metadata_divisor: 32,
        texture_object_bytes: 32 * 1024,
        pipeline_object_bytes: 16 * 1024,
        bind_group_layout_object_bytes: 0,
        bind_group_object_bytes: 512,
    };

    #[test]
    fn the_overhead_model_rounds_chunks_and_stages() {
        let b = |bytes, staged| OVERHEAD.buffer_charge(GpuBuffer { bytes, staged }).unwrap();
        assert_eq!(b(256, false), 128 * 1024, "under a granule: one chunk");
        assert_eq!(b(16 * 1024, false), 16 * 1024);
        assert_eq!(b(16 * 1024 + 4, false), 32 * 1024);
        assert_eq!(
            b(16 * 1024 + 4, true),
            64 * 1024,
            "a staged buffer is charged twice"
        );
        let buffers = [
            GpuBuffer {
                bytes: 16 * 1024 + 4,
                staged: false,
            },
            GpuBuffer {
                bytes: 256,
                staged: true,
            },
        ];
        let memory = OVERHEAD.charge(&buffers, GpuObjects::NONE).unwrap();
        assert_eq!(memory.requested_bytes, 16 * 1024 + 260);
        assert_eq!(memory.leased_bytes().unwrap(), 32 * 1024 + 256 * 1024);
        // One pipeline, one layout and three bind groups add their
        // allowances to the padding, never to the requested bytes.
        let objects = GpuObjects {
            pipelines: 1,
            bind_group_layouts: 1,
            bind_groups: 3,
        };
        assert_eq!(
            OVERHEAD.objects_charge(objects).unwrap(),
            16 * 1024 + 3 * 512
        );
        let with = OVERHEAD.charge(&buffers, objects).unwrap();
        assert_eq!(with.requested_bytes, memory.requested_bytes);
        assert_eq!(
            with.padding_estimate_bytes,
            memory.padding_estimate_bytes + 16 * 1024 + 3 * 512
        );
        let huge = GpuObjects {
            bind_groups: u64::MAX,
            ..objects
        };
        assert!(OVERHEAD.objects_charge(huge).is_err());
        // 96 x 96 RGBA8: 128 x 128 x 4 = 65536, + 2048, to 81920, + 32768.
        assert_eq!(OVERHEAD.texture_charge(96, 96, 4).unwrap(), 114_688);
        assert!(OVERHEAD
            .texture_charge(u32::MAX, u32::MAX, u64::MAX)
            .is_err());
    }

    #[test]
    fn padding_alone_is_refused_with_a_typed_error() {
        // A budget that admits the requested bytes exactly, so only the
        // padding the model charges can push the lease over it.
        let buffers = [
            GpuBuffer {
                bytes: 96 * 96 * 16,
                staged: false,
            },
            GpuBuffer {
                bytes: 96 * 96 * 16,
                staged: false,
            },
            GpuBuffer {
                bytes: 96 * 96 * 16,
                staged: false,
            },
            GpuBuffer {
                bytes: 256,
                staged: true,
            },
        ];
        let memory = OVERHEAD.charge(&buffers, GpuObjects::NONE).unwrap();
        assert!(memory.padding_estimate_bytes > 0);
        let governor = crate::MemoryGovernor::new(memory.requested_bytes).unwrap();
        let charged = memory.leased_bytes().unwrap();
        assert_eq!(
            governor
                .try_acquire(crate::MemoryKind::Gpu, charged)
                .unwrap_err(),
            MemoryError::BudgetExceeded {
                requested_bytes: charged,
                active_bytes: 0,
                budget_bytes: memory.requested_bytes,
            }
        );
        // The requested bytes alone would have fitted.
        drop(
            governor
                .try_acquire(crate::MemoryKind::Gpu, memory.requested_bytes)
                .unwrap(),
        );
    }

    #[test]
    fn a_prediction_counts_transfer_both_ways() {
        let model = CostModel {
            measured_on: "test",
            cpu_ns_per_pixel_kernel: 1.0,
            gpu_fixed_ns: 1000.0,
            transfer_ns_per_byte: 0.1,
            gpu_ns_per_pixel_kernel: 0.0,
        };
        let small = model.predict(10, 1);
        assert_eq!(small.transfer_bytes, 160);
        assert!(!small.gpu_wins(), "{small:?}");
        // 1e6 px x 3 kernels: CPU 3 ms; GPU 1 us + 2 x 16 MB x 0.1 ns = 3.2 ms.
        assert!(!model.predict(1_000_000, 3).gpu_wins());
        assert!(model.predict(1_000_000, 4).gpu_wins());
    }
}
