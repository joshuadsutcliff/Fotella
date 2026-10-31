//! Execute an accepted pressure plan.
//!
//! [`crate::plan_float_work`] decides; [`execute_plan`] carries the decision
//! out, step by step, in the plan's order:
//!
//! 1. `EvictDecodedPreviewsAndResidentThumbnails` runs every relief hook
//!    registered with the governor, so their leases are back before this job
//!    takes its first one.
//! 2. `SerializeDecodeAndRender` holds the governor's job lock exclusively for
//!    the whole job, so no other decode or render job overlaps it. Without
//!    the step the job holds the lock shared, like any other job.
//! 3. The plan's peak is admitted against the governor's free bytes before
//!    any pixel is allocated; a short budget is the typed error, here.
//! 4. The path runs with the plan's own dimensions: `LowerInteractiveProxy`
//!    builds the proxy at its width and height, `UseTiles` builds the source
//!    on the plan's edge and halo and hands that geometry to
//!    [`crate::render_tiled`], `SpillIntermediates` keeps every frame on the
//!    spill file, and `StreamFullResolutionExport` streams the export row by
//!    row through [`fotella_export::export_tiled`].

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use fotella_core::{MemoryError, MemoryGovernor, PixelPath, PressureDecision, PressureStep};
use fotella_export::{ColourRecord, ExportFormat, MetadataPolicy};
use fotella_image::tiled::{LeasedImage, TileSource, TiledImage};
use fotella_image::SourceColour;

use fotella_core::backend::{BackendRecord, NodeStage};

use crate::backend::{cpu_node, export_encode_decl, Backends};
use crate::error::{EditError, Result};
use crate::render::{ExportShape, TileGeometry, SOURCE_READ_EDGE};
use crate::StackRecord;

/// Where an executed full-resolution job writes.
#[derive(Clone, Copy)]
pub struct ExportTarget<'a> {
    /// Encoded format.
    pub format: ExportFormat,
    /// New file to create.
    pub path: &'a Path,
    /// What decode recorded about the source's colour.
    pub source_colour: &'a SourceColour,
    /// Per-photo metadata policy.
    pub metadata: MetadataPolicy<'a>,
}

impl ExportTarget<'_> {
    /// The export the plan must leave room for.
    pub fn shape(&self) -> Result<ExportShape> {
        Ok(ExportShape {
            format: self.format,
            metadata_bytes: fotella_export::metadata_lease_bytes(self.metadata, self.format)?,
        })
    }
}

/// What an executed plan produced.
#[derive(Debug)]
pub enum Output {
    /// The full-resolution file was written.
    Exported(ColourRecord),
    /// A contiguous frame or interactive proxy, still leased.
    Image(LeasedImage),
    /// A tiled frame, still leased.
    Tiled(TiledImage),
}

/// The executed plan: its output and the actions it performed, in order.
#[derive(Debug)]
pub struct Execution {
    /// What the job produced.
    pub output: Output,
    /// The plan steps carried out.
    pub performed: Vec<PressureStep>,
    /// Bytes the relief hooks returned before the job's first lease.
    pub relieved_bytes: u64,
    /// Every node the job ran, the backend that ran it and why it was not
    /// the requested one.
    pub nodes: BackendRecord,
}

/// The last run identifier [`execute_plan_with`] assigned in this process.
static LAST_RUN: AtomicU64 = AtomicU64::new(0);

/// The identifier of the most recent run [`execute_plan_with`] started in
/// this process, or 0 before the first. Each run takes the next integer, so
/// a report can name the run that produced its rows.
pub fn last_run_id() -> u64 {
    LAST_RUN.load(Ordering::SeqCst)
}

/// Carry out `plan` for `record` over `source`, every node on the CPU.
///
/// `export` must be present exactly when the plan is a full export. The
/// source must have the plan's dimensions.
pub fn execute_plan(
    record: &StackRecord,
    plan: &PressureDecision,
    source: &mut dyn TileSource,
    source_id: u64,
    governor: &MemoryGovernor,
    export: Option<ExportTarget<'_>>,
) -> Result<Execution> {
    execute_plan_with(
        record,
        plan,
        source,
        source_id,
        governor,
        export,
        &Backends::cpu(),
    )
}

/// [`execute_plan`] with the job's backends. A full export runs the
/// canonical CPU kernels whatever the request, and records that; an
/// interactive contiguous or proxy job offers its GPU-capable nodes to
/// `backends`; a tiled job runs on the CPU.
pub fn execute_plan_with(
    record: &StackRecord,
    plan: &PressureDecision,
    source: &mut dyn TileSource,
    source_id: u64,
    governor: &MemoryGovernor,
    export: Option<ExportTarget<'_>>,
    backends: &Backends<'_>,
) -> Result<Execution> {
    if source.dimensions() != (plan.width, plan.height) {
        return Err(EditError::PlanMismatch(format!(
            "the source is {:?}, the plan was made for {} x {}",
            source.dimensions(),
            plan.width,
            plan.height
        )));
    }
    if plan.full_export != export.is_some() {
        return Err(EditError::PlanMismatch(
            "an export target is required exactly when the plan is a full export".to_string(),
        ));
    }
    let mut performed = Vec::new();
    let mut relieved_bytes = 0;
    if plan
        .steps
        .contains(&PressureStep::EvictDecodedPreviewsAndResidentThumbnails)
    {
        relieved_bytes = governor.relieve_pressure();
        performed.push(PressureStep::EvictDecodedPreviewsAndResidentThumbnails);
    }
    let serialize = plan.steps.contains(&PressureStep::SerializeDecodeAndRender);
    let (_exclusive, _shared) = if serialize {
        performed.push(PressureStep::SerializeDecodeAndRender);
        (Some(governor.exclusive_job()), None)
    } else {
        (None, Some(governor.shared_job()))
    };

    let available = governor.available_bytes();
    if available < plan.peak_bytes {
        return Err(EditError::Memory(MemoryError::BudgetExceeded {
            requested_bytes: plan.peak_bytes,
            active_bytes: governor.budget_bytes() - available,
            budget_bytes: governor.budget_bytes(),
        }));
    }

    let stage = if export.is_some() {
        NodeStage::Export
    } else {
        NodeStage::Preview
    };
    let mut nodes = BackendRecord {
        run: Some(LAST_RUN.fetch_add(1, Ordering::SeqCst) + 1),
        ..Default::default()
    };
    let encode_node = || {
        cpu_node(
            export_encode_decl(),
            NodeStage::Encode,
            backends.request,
            None,
        )
    };
    let output = match plan.path {
        PixelPath::Contiguous => {
            let image =
                fotella_image::tiled::linear_from_source(source, SOURCE_READ_EDGE, governor)?;
            let rendered = crate::render::render_contiguous(
                record, image, source_id, governor, backends, stage, &mut nodes,
            )?;
            match export {
                Some(target) => Output::Exported(
                    fotella_export::export_linear(
                        rendered.image(),
                        target.source_colour,
                        target.format,
                        target.path,
                        target.metadata,
                        governor,
                    )
                    .inspect(|_| nodes.push(encode_node()))?,
                ),
                None => Output::Image(rendered),
            }
        }
        PixelPath::Proxy { width, height } => {
            let proxy = fotella_image::tiled::proxy_from_source(
                source,
                SOURCE_READ_EDGE,
                width,
                height,
                governor,
            )?;
            performed.push(PressureStep::LowerInteractiveProxy { width, height });
            Output::Image(crate::render::render_contiguous(
                record, proxy, source_id, governor, backends, stage, &mut nodes,
            )?)
        }
        PixelPath::Tiled { edge, halo } => {
            let tiles = TileGeometry { edge, halo };
            performed.push(PressureStep::UseTiles { edge, halo });
            let spill = plan
                .steps
                .iter()
                .find(|s| matches!(s, PressureStep::SpillIntermediates { .. }));
            if let Some(step) = spill {
                performed.push(step.clone());
            }
            let frame = TiledImage::from_source(source, edge, halo, spill.is_some(), governor)?;
            let rendered = crate::render::render_tiled_recorded(
                record, frame, source_id, governor, tiles, backends, stage, &mut nodes,
            )?;
            match export {
                Some(target) => {
                    let colour = fotella_export::export_tiled(
                        &rendered,
                        target.source_colour,
                        target.format,
                        target.path,
                        target.metadata,
                        governor,
                    )?;
                    performed.push(PressureStep::StreamFullResolutionExport);
                    nodes.push(encode_node());
                    Output::Exported(colour)
                }
                None => Output::Tiled(rendered),
            }
        }
    };
    Ok(Execution {
        output,
        performed,
        relieved_bytes,
        nodes,
    })
}
