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
use std::time::{Duration, Instant};

use fotella_core::cancel::{AdmissionError, AdmissionMode, AdmissionPermit, AdmissionRequest};
use fotella_core::{CancelToken, MemoryGovernor, PixelPath, PressureDecision, PressureStep};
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

/// How long the legacy entry points wait for the job gate and for credit.
/// They blocked without a bound before admission existed; this is the same
/// wait with an end, so a stuck job cannot hold a caller for ever.
const LEGACY_WAIT: Duration = Duration::from_secs(600);

/// Why an admitted run did not produce an output.
#[derive(Debug, thiserror::Error)]
pub enum AdmittedError {
    /// The plan, source or a pass refused.
    #[error(transparent)]
    Edit(#[from] EditError),
    /// A unit of work could not take the job gate, or the token was set at a
    /// boundary between units.
    #[error(transparent)]
    Admission(#[from] AdmissionError),
}

impl From<fotella_image::tiled::TiledImageError> for AdmittedError {
    fn from(error: fotella_image::tiled::TiledImageError) -> Self {
        Self::Edit(error.into())
    }
}

impl From<fotella_export::ExportError> for AdmittedError {
    fn from(error: fotella_export::ExportError) -> Self {
        Self::Edit(error.into())
    }
}

impl AdmittedError {
    /// This error as an [`EditError`], for the entry points that predate
    /// admission.
    fn into_edit(self) -> EditError {
        match self {
            Self::Edit(error) => error,
            Self::Admission(AdmissionError::Refused(error)) => EditError::Memory(error),
            Self::Admission(other) => EditError::AdmissionWait {
                reason: other.to_string(),
            },
        }
    }
}

fn check_plan(plan: &PressureDecision, source: &dyn TileSource, has_export: bool) -> Result<()> {
    if source.dimensions() != (plan.width, plan.height) {
        return Err(EditError::PlanMismatch(format!(
            "the source is {:?}, the plan was made for {} x {}",
            source.dimensions(),
            plan.width,
            plan.height
        )));
    }
    if plan.full_export != has_export {
        return Err(EditError::PlanMismatch(
            "an export target is required exactly when the plan is a full export".to_string(),
        ));
    }
    Ok(())
}

/// [`execute_plan`] with the job's backends. A full export runs the
/// canonical CPU kernels whatever the request, and records that; an
/// interactive contiguous or proxy job offers its GPU-capable nodes to
/// `backends`; a tiled job runs on the CPU.
///
/// This admits the job itself, after the plan's first pressure step: on a
/// shortfall of free bytes it relieves, takes exclusivity and relieves again,
/// on every pixel path, then refuses with the typed memory error. The pass
/// code runs on the permit's governor, so nothing beneath it takes the job
/// gate again. A caller that must admit before it decodes uses
/// [`execute_plan_admitted`].
pub fn execute_plan_with(
    record: &StackRecord,
    plan: &PressureDecision,
    source: &mut dyn TileSource,
    source_id: u64,
    governor: &MemoryGovernor,
    export: Option<ExportTarget<'_>>,
    backends: &Backends<'_>,
) -> Result<Execution> {
    check_plan(plan, source, export.is_some())?;
    let relieved = if plan
        .steps
        .contains(&PressureStep::EvictDecodedPreviewsAndResidentThumbnails)
    {
        governor.relieve_pressure()
    } else {
        0
    };
    let mode = if plan.steps.contains(&PressureStep::SerializeDecodeAndRender) {
        AdmissionMode::Exclusive
    } else {
        AdmissionMode::Shared
    };
    let cancel = CancelToken::new();
    let permit = governor
        .admit_with_deadline(
            AdmissionRequest {
                peak_bytes: plan.peak_bytes,
                mode,
            },
            &cancel,
            Instant::now() + LEGACY_WAIT,
        )
        .map_err(|error| match error {
            AdmissionError::Refused(error) => EditError::Memory(error),
            other => EditError::AdmissionWait {
                reason: other.to_string(),
            },
        })?;
    let mut done = execute_plan_admitted(
        record, plan, source, source_id, &permit, export, backends, &cancel,
    )
    .map_err(AdmittedError::into_edit)?;
    done.relieved_bytes += relieved;
    Ok(done)
}

/// Carry out `plan` under a permit admitted before the source was decoded.
///
/// Every lease the passes take is drawn from the permit's reservation, whose
/// peak must cover the plan's: a smaller permit is a plan mismatch. A plan
/// that serializes decode and render needs an exclusive permit. The job
/// takes the permit's gate unit across the run and yields it, when an
/// exclusive job is queued, between source read, render and export; `cancel`
/// is observed at the same boundaries.
#[allow(clippy::too_many_arguments)]
pub fn execute_plan_admitted(
    record: &StackRecord,
    plan: &PressureDecision,
    source: &mut dyn TileSource,
    source_id: u64,
    permit: &AdmissionPermit,
    export: Option<ExportTarget<'_>>,
    backends: &Backends<'_>,
    cancel: &CancelToken,
) -> std::result::Result<Execution, AdmittedError> {
    check_plan(plan, source, export.is_some())?;
    let serialize = plan.steps.contains(&PressureStep::SerializeDecodeAndRender);
    if serialize && permit.mode() != AdmissionMode::Exclusive {
        return Err(EditError::PlanMismatch(
            "a plan that serializes decode and render needs an exclusive permit".to_string(),
        )
        .into());
    }
    if permit.peak_bytes() < plan.peak_bytes {
        return Err(EditError::PlanMismatch(format!(
            "the permit reserves {} bytes, the plan peaks at {}",
            permit.peak_bytes(),
            plan.peak_bytes
        ))
        .into());
    }
    let governor = permit.governor();
    let mut performed = Vec::new();
    if plan
        .steps
        .contains(&PressureStep::EvictDecodedPreviewsAndResidentThumbnails)
    {
        performed.push(PressureStep::EvictDecodedPreviewsAndResidentThumbnails);
    }
    if serialize {
        performed.push(PressureStep::SerializeDecodeAndRender);
    }
    let relieved_bytes = permit.relieved_bytes();
    let mut unit = permit.unit(cancel)?;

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
            unit.yield_unit(cancel)?;
            let rendered = crate::render::render_contiguous(
                record, image, source_id, governor, backends, stage, &mut nodes,
            )?;
            unit.yield_unit(cancel)?;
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
            unit.yield_unit(cancel)?;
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
            unit.yield_unit(cancel)?;
            let rendered = crate::render::render_tiled_recorded(
                record, frame, source_id, governor, tiles, backends, stage, &mut nodes,
            )?;
            unit.yield_unit(cancel)?;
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
    drop(unit);
    Ok(Execution {
        output,
        performed,
        relieved_bytes,
        nodes,
    })
}
