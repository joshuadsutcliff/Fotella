//! Node declarations for the edit operations, and the backend choice the
//! executor makes for each node.
//!
//! [`decl`] is what each operation declares: the backends it has in this
//! build, precision, tiling and halo, scratch and determinism. [`Backends`]
//! is what a job is given: the requested backend, the accelerator or the
//! reason there is none, and the cost model `Automatic` predicts with. The
//! executor ([`crate::render`]) reads both at execution time and appends an
//! [`ExecutedNode`] for each node it runs.
//!
//! Year-one policy, from the float pipeline plan's backend table:
//!
//! - `Cpu` runs every node on the CPU.
//! - `Gpu` runs every node with a GPU kernel on the GPU in a preview, and
//!   reports every node that ran on the CPU with its reason.
//! - `Automatic` runs a run of consecutive GPU-capable nodes on the GPU only
//!   when the cost model predicts a win for that frame size and transfer.
//! - Export ignores the preference and runs the canonical CPU kernels, and
//!   says so in every export row.
//! - The tiled path runs the canonical CPU kernels.

use fotella_core::backend::{
    Backend, BackendRecord, CostModel, Determinism, ExecutedNode, NodeDecl, NodeStage, Precision,
    Provenance, Ran, Tiling,
};
use fotella_core::ComputeBackend;
use fotella_image::accel::{PixelAccelerator, PixelKernel};

use crate::op::{Flip, Op, Rotate};
use crate::record::EditStack;

/// The reason every export row carries under a GPU or Automatic request.
pub const EXPORT_IGNORES_PREFERENCE: &str = "export ignores the backend preference in year one";

/// The reason a node on the tiled path ran on the CPU.
pub const TILED_PATH_IS_CPU: &str =
    "the tiled path runs the canonical CPU kernels; GPU preview kernels run on contiguous and proxy frames";

/// The reason a version 1 node ran on the CPU.
pub const RENDER_V1_IS_CPU: &str =
    "render version 1 is the frozen byte path and runs only on the CPU";

/// The reason an identity operation ran nothing on a GPU.
pub const IDENTITY_RUNS_NOTHING: &str = "the operation is the identity, so there is nothing to run";

const CPU_ONLY: &[Backend] = &[Backend::Cpu];
const CPU_AND_GPU: &[Backend] = &[Backend::Cpu, Backend::Gpu];

const NO_KERNEL_PIXEL_LOCAL: &str =
    "pixel-local and eligible for a GPU preview, but no GPU kernel is implemented for it yet";
const NO_KERNEL_NEIGHBOURHOOD: &str =
    "eligible for a GPU preview now that the tiled CPU path exists, but no GPU kernel is implemented for it yet";
const NO_KERNEL_GEOMETRY: &str =
    "geometry is canonical on the CPU; a GPU preview waits for parity tests";
const NO_KERNEL_CPU_YEAR_ONE: &str = "Retouch and Text stay on the CPU in year one";
const NO_KERNEL_POSITIONAL: &str =
    "position-dependent, and no GPU kernel is implemented for it yet";
const NO_KERNEL_GRAIN: &str =
    "its seeded noise stream is defined on the CPU, and no GPU kernel reproduces it";

/// The GPU kernel for `op`, when one exists.
pub fn pixel_kernel(op: &Op) -> Option<PixelKernel> {
    Some(match op {
        Op::Exposure(stops) => PixelKernel::Exposure { stops: *stops },
        Op::Contrast(mult) => PixelKernel::Contrast { mult: *mult },
        Op::WhiteBalance(shift) => PixelKernel::WhiteBalance { shift: *shift },
        Op::Saturation(mult) => PixelKernel::Saturation { mult: *mult },
        Op::Levels(l) => PixelKernel::Levels {
            black: l.black(),
            white: l.white(),
        },
        _ => return None,
    })
}

fn name(op: &Op) -> &'static str {
    match op {
        Op::Rotate(_) => "Rotate",
        Op::Flip(_) => "Flip",
        Op::Crop(_) => "Crop",
        Op::Straighten(_) => "Straighten",
        Op::RedEye(_) => "Red-eye",
        Op::Retouch(_) => "Retouch",
        Op::Levels(_) => "Levels",
        Op::Exposure(_) => "Exposure",
        Op::Contrast(_) => "Contrast",
        Op::WhiteBalance(_) => "White balance",
        Op::Saturation(_) => "Saturation",
        Op::FillLight(_) => "Fill light",
        Op::Highlights(_) => "Highlights",
        Op::Shadows(_) => "Shadows",
        Op::ColorTemperature(_) => "Colour temperature",
        Op::NeutralBalance(_) => "Neutral balance",
        Op::Sharpen(_) => "Sharpen",
        Op::FilteredBw(_) => "Filtered B&W",
        Op::FocalBw(_) => "Focal B&W",
        Op::GraduatedTint(_) => "Graduated tint",
        Op::Sepia(_) => "Sepia",
        Op::Warmify(_) => "Warmify",
        Op::Tint(_) => "Tint",
        Op::Invert(_) => "Invert",
        Op::Posterize(_) => "Posterize",
        Op::Pixelate(_) => "Pixelate",
        Op::Vignette(_) => "Vignette",
        Op::Border(_) => "Border",
        Op::Polaroid(_) => "Polaroid",
        Op::DropShadow(_) => "Drop shadow",
        Op::MuseumMatte(_) => "Museum matte",
        Op::Cinemascope(_) => "Cinemascope",
        Op::Infrared(_) => "Infrared film",
        Op::HeatMap(_) => "Heat map",
        Op::DuoTone(_) => "Duo-tone",
        Op::PencilSketch(_) => "Pencil sketch",
        Op::Neon(_) => "Neon",
        Op::ComicBook(_) => "Comic book",
        Op::Lomo(_) => "Lomo",
        Op::Holga(_) => "Holga",
        Op::Hdr(_) => "HDR",
        Op::Orton(_) => "Orton",
        Op::Sixties(_) => "1960's",
        Op::CrossProcess(_) => "Cross process",
        Op::Boost(_) => "Boost",
        Op::Soften(_) => "Soften",
        Op::FocalZoom(_) => "Focal zoom",
        Op::SoftFocus(_) => "Soft focus",
        Op::Glow(_) => "Glow",
        Op::FilmGrain(_) => "Film grain",
        Op::Text(_) => "Text",
    }
}

/// What `op` declares when it runs on a `width` by `height` frame under
/// render version 2 (`float`) or version 1.
pub fn decl(op: &Op, width: u32, height: u32, float: bool) -> NodeDecl {
    use fotella_image::tiled::schedule;
    let gpu = float && pixel_kernel(op).is_some();
    let (tiling, per_px, fixed, no_gpu) = match op {
        Op::Rotate(_) | Op::Flip(_) | Op::Crop(_) => {
            (Tiling::Tiles { halo: 0 }, 16, 0, NO_KERNEL_GEOMETRY)
        }
        Op::Straighten(_) => (Tiling::Tiles { halo: 1 }, 16, 0, NO_KERNEL_GEOMETRY),
        Op::Sharpen(_) => (Tiling::Tiles { halo: 1 }, 48, 0, NO_KERNEL_NEIGHBOURHOOD),
        Op::SoftFocus(_) => (
            Tiling::Tiles {
                halo: schedule::soft_focus_radius(width, height),
            },
            36,
            0,
            NO_KERNEL_NEIGHBOURHOOD,
        ),
        Op::Glow(g) => (
            Tiling::Tiles {
                halo: schedule::glow_radius(g.radius(), width, height),
            },
            36,
            0,
            NO_KERNEL_NEIGHBOURHOOD,
        ),
        Op::Pixelate(f) => (
            Tiling::Tiles {
                halo: if *f == 0.0 {
                    0
                } else {
                    fotella_image::pixelate_block(*f, width, height)
                },
            },
            36,
            0,
            NO_KERNEL_NEIGHBOURHOOD,
        ),
        // The stylise neighbourhood ops: Pencil Sketch blurs, so it admits the
        // blur radius; Neon and Comic Book read a one-pixel Sobel window.
        Op::PencilSketch(v) => (
            Tiling::Tiles {
                halo: if *v == 0.0 {
                    0
                } else {
                    fotella_image::sketch_radius(width, height)
                },
            },
            36,
            0,
            NO_KERNEL_NEIGHBOURHOOD,
        ),
        Op::Neon(v) | Op::ComicBook(v) => (
            Tiling::Tiles {
                halo: u32::from(*v != 0.0),
            },
            20,
            0,
            NO_KERNEL_NEIGHBOURHOOD,
        ),
        // The blurred-blend looks admit their blur radius; Focal Zoom admits
        // the longest distance a zoom sample travels.
        Op::Soften(v) | Op::Orton(v) | Op::Hdr(v) | Op::Holga(v) => {
            let look = match op {
                Op::Soften(_) => fotella_image::BlurLook::Soften,
                Op::Orton(_) => fotella_image::BlurLook::Orton,
                Op::Hdr(_) => fotella_image::BlurLook::Hdr,
                _ => fotella_image::BlurLook::Holga,
            };
            (
                Tiling::Tiles {
                    halo: if *v == 0.0 {
                        0
                    } else {
                        look.radius(width, height)
                    },
                },
                36,
                0,
                NO_KERNEL_NEIGHBOURHOOD,
            )
        }
        Op::FocalZoom(v) => (
            Tiling::Tiles {
                halo: fotella_image::zoom_reach(width, height, *v),
            },
            24,
            0,
            NO_KERNEL_NEIGHBOURHOOD,
        ),
        Op::Retouch(_) => (Tiling::WholeFrame, 0, 0, NO_KERNEL_CPU_YEAR_ONE),
        Op::Text(t) => (
            Tiling::Tiles { halo: 0 },
            0,
            crate::text::text_mask_bytes(width, height, t).map_or(0, |(b, k)| b.max(k)),
            NO_KERNEL_CPU_YEAR_ONE,
        ),
        Op::RedEye(_)
        | Op::FocalBw(_)
        | Op::GraduatedTint(_)
        | Op::Vignette(_)
        | Op::Lomo(_)
        | Op::Border(_)
        | Op::Cinemascope(_) => (Tiling::Tiles { halo: 0 }, 0, 0, NO_KERNEL_POSITIONAL),
        // A frame that scales the photo down reads a window of the source for
        // every output tile and keeps a copy of the frame in the contiguous
        // kernel (16 bytes a pixel).
        Op::Polaroid(_) | Op::DropShadow(_) | Op::MuseumMatte(_) => {
            (Tiling::Tiles { halo: 0 }, 16, 0, NO_KERNEL_NEIGHBOURHOOD)
        }
        Op::FilmGrain(_) => (Tiling::Tiles { halo: 0 }, 0, 0, NO_KERNEL_GRAIN),
        _ => (Tiling::Tiles { halo: 0 }, 0, 0, NO_KERNEL_PIXEL_LOCAL),
    };
    NodeDecl {
        name: name(op),
        backends: if gpu { CPU_AND_GPU } else { CPU_ONLY },
        no_gpu: if gpu {
            None
        } else if float {
            Some(no_gpu)
        } else {
            Some(RENDER_V1_IS_CPU)
        },
        precision: if float {
            Precision::LinearF32
        } else {
            Precision::SrgbU8
        },
        tiling: if float { tiling } else { Tiling::WholeFrame },
        scratch_bytes_per_pixel: per_px,
        fixed_scratch_bytes: fixed,
        determinism: Determinism::BitExact,
        gpu_determinism: gpu.then_some(Determinism::WithinCodes { codes: 1 }),
    }
}

/// The export's encode node.
pub fn export_encode_decl() -> NodeDecl {
    NodeDecl {
        name: "Export",
        backends: CPU_ONLY,
        no_gpu: Some("the export transform and encode are canonical on the CPU in year one"),
        precision: Precision::Encoded,
        tiling: Tiling::Tiles { halo: 0 },
        scratch_bytes_per_pixel: 0,
        fixed_scratch_bytes: 0,
        determinism: Determinism::BitExact,
        gpu_determinism: None,
    }
}

/// What a job runs with.
#[derive(Clone, Copy)]
pub struct Backends<'a> {
    /// The settings' request.
    pub request: ComputeBackend,
    /// The accelerator, or why there is none.
    pub gpu: Result<&'a dyn PixelAccelerator, &'a str>,
    /// The model `Automatic` predicts with.
    pub cost: CostModel,
}

/// The model used when no measured one is supplied: it never predicts a GPU
/// win, so `Automatic` without a measured model stays on the CPU and says why.
pub const NO_COST_MODEL: CostModel = CostModel {
    measured_on: "no measurement supplied",
    cpu_ns_per_pixel_kernel: 0.0,
    gpu_fixed_ns: f64::INFINITY,
    transfer_ns_per_byte: 0.0,
    gpu_ns_per_pixel_kernel: 0.0,
};

impl Backends<'static> {
    /// Every node on the CPU, as the settings asked.
    pub fn cpu() -> Self {
        Backends {
            request: ComputeBackend::Cpu,
            gpu: Err("the job was given no GPU accelerator"),
            cost: NO_COST_MODEL,
        }
    }
}

impl std::fmt::Debug for Backends<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Backends")
            .field("request", &self.request)
            .field("gpu", &self.gpu.map(|g| g.device()))
            .field("cost", &self.cost)
            .finish()
    }
}

/// A CPU node for `op`, with the reason it is not on a GPU when the request
/// preferred one: `reason` when given, otherwise the node's own declaration.
pub(crate) fn cpu_node(
    decl: NodeDecl,
    stage: NodeStage,
    request: ComputeBackend,
    reason: Option<String>,
) -> ExecutedNode {
    let ran = if stage.is_export() {
        Ran::CpuCanonical
    } else {
        Ran::Cpu
    };
    let mut node = ExecutedNode::new(decl, stage, request, ran);
    if request != ComputeBackend::Cpu {
        node.reason = Some(match reason {
            _ if stage.is_export() => EXPORT_IGNORES_PREFERENCE.to_string(),
            Some(r) => r,
            None => node
                .decl
                .no_gpu
                .unwrap_or("the executor chose the CPU")
                .to_string(),
        });
    }
    node
}

/// The decode node: `RAW decode` or `Decode`.
pub fn decode_decl(raw: bool) -> NodeDecl {
    NodeDecl {
        name: if raw { "RAW decode" } else { "Decode" },
        backends: CPU_ONLY,
        no_gpu: Some(
            "decode is canonical on the CPU; the year-one backend table defers a GPU decode",
        ),
        precision: Precision::Source,
        tiling: Tiling::WholeFrame,
        scratch_bytes_per_pixel: 0,
        fixed_scratch_bytes: 0,
        determinism: Determinism::BitExact,
        gpu_determinism: None,
    }
}

/// A decode that ran on the CPU under `request`.
pub fn decode_node(raw: bool, request: ComputeBackend) -> ExecutedNode {
    cpu_node(decode_decl(raw), NodeStage::Decode, request, None)
}

/// A still decoder contract decode that ran on the CPU under `request`,
/// named for its family (for example `TIFF decode`), with the same
/// declaration as [`decode_decl`] otherwise.
pub fn source_decode_node(name: &'static str, request: ComputeBackend) -> ExecutedNode {
    let decl = NodeDecl {
        name,
        ..decode_decl(false)
    };
    cpu_node(decl, NodeStage::Decode, request, None)
}

/// The record of a version 1 render of `stack` on a `width` by `height`
/// frame in `stage`: every node the byte renderer ran, on the CPU. The byte
/// kernels emit no record, so this is rebuilt from the stack after the render
/// and is marked [`Provenance::RebuiltFromV1Stack`].
pub fn record_v1(
    stack: &EditStack,
    width: u32,
    height: u32,
    stage: NodeStage,
    request: ComputeBackend,
) -> BackendRecord {
    let mut record = BackendRecord {
        provenance: Provenance::RebuiltFromV1Stack,
        ..Default::default()
    };
    for op in stack.ops() {
        if matches!(op, Op::Rotate(Rotate::None)) || matches!(&op, Op::Flip(f) if *f == Flip::NONE)
        {
            continue;
        }
        let reason = (stage != NodeStage::Export).then(|| RENDER_V1_IS_CPU.to_string());
        record.push(cpu_node(
            decl(&op, width, height, false),
            stage,
            request,
            reason,
        ));
    }
    if stage == NodeStage::Export {
        record.push(cpu_node(
            export_encode_decl(),
            NodeStage::Encode,
            request,
            None,
        ));
    }
    record
}
