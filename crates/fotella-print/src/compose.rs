//! The band composer: fills horizontal strips of a page from the sources.
//!
//! The unit of memory is the slot raster. A band needs every slot that
//! crosses it, so a slot is rendered once into an RGB8 raster the size of its
//! pixel rectangle, kept while bands still cross it, and dropped when a band
//! starts below it. A source is decoded, rendered through the edit
//! executor, resampled into its raster and released before the next photo
//! starts, so no more than one source is ever alive.
//!
//! Every allocation sits under a lease taken first. The job runs under one
//! [`AdmissionPermit`] sized by [`plan_document`], and every lease is drawn
//! from that reservation.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use fotella_core::cancel::{AdmissionMode, AdmissionPermit, AdmissionRequest};
use fotella_core::durable::{file_key, stat_source, UncachedReader, PUBLISH_SCRATCH_BYTES};
use fotella_core::output::{OutputJobId, OutputProgress};
use fotella_core::{
    CancelToken, MemoryError, MemoryGovernor, MemoryKind, MemoryLease, PressureDecision,
    PressureStep,
};
use fotella_edit::execute::{execute_plan_admitted, AdmittedError};
use fotella_edit::render::V1RenderError;
use fotella_edit::{
    plan_float_work, Backends, EditError, EditStack, FloatStack, FloatWork, Output, StackRecord,
    TextBox,
};
use fotella_export::{ExportError, ExportFormat, MetadataPolicy};
use fotella_image::source::CONVERSION_SCRATCH_BYTES;
use fotella_image::tiled::{LeasedImage, TileSource, TiledImage, TiledImageError};
use fotella_image::{
    probe_source_file, BuiltinProfile, ImageError, LinearImage, Profile, SourceColour,
    SourceFamily, Transform,
};

use crate::layout::{
    check_document, fit_px, page_px, slot_px_rect, FitMode, LayoutDocument, OutputProfile, PxRect,
    BAND_ROWS, CAPTION_HEIGHT_PT, MAX_COLLAGE_INPUTS,
};
use crate::pdf::{OutputObserver, OutputStage};
use crate::{OutputError, OutputReport, OutputSource, OutputSources};

/// The least a source's render may be planned under beyond the samples it
/// keeps. A source whose contiguous render fits in this much (plus its
/// samples) is rendered contiguous at any budget; a larger one is tiled.
pub const SOURCE_RENDER_FLOOR_BYTES: u64 = 24 << 20;

/// The most a tiled source's resample reads at a time when the picture turns
/// by a quarter, in bytes. Rows of a quarter-turned tiled frame are columns,
/// so the resample caches a strip of columns.
const RESAMPLE_STRIP_BYTES: u64 = 2 << 20;

/// Caption text fills this share of the caption strip's height.
const CAPTION_TEXT_SHARE: f32 = 0.6;

/// Longest caption, in characters.
const CAPTION_MAX_CHARS: usize = 64;

/// Fixed slack in a resample scratch lease, for the small tap tables.
const SCRATCH_SLACK_BYTES: u64 = 4096;

fn changed(src: &OutputSource) -> OutputError {
    OutputError::SourceChanged {
        path: src.path.clone(),
    }
}

fn decode_error(path: &Path, reason: impl Into<String>) -> OutputError {
    OutputError::SourceDecode {
        path: path.to_path_buf(),
        reason: reason.into(),
    }
}

fn image_error(path: &Path, e: ImageError) -> OutputError {
    match e {
        ImageError::Memory { source, .. } => OutputError::Memory(source),
        other => decode_error(path, other.to_string()),
    }
}

fn edit_error(path: &Path, e: EditError) -> OutputError {
    match e {
        EditError::Memory(m) => OutputError::Memory(m),
        other => decode_error(path, other.to_string()),
    }
}

fn admitted_error(path: &Path, e: AdmittedError) -> OutputError {
    match e {
        AdmittedError::Admission(a) => a.into(),
        AdmittedError::Edit(e) => edit_error(path, e),
    }
}

fn tiled_error(path: &Path, e: TiledImageError) -> OutputError {
    match e {
        TiledImageError::Memory(m) => OutputError::Memory(m),
        other => decode_error(path, other.to_string()),
    }
}

fn check_cancel(cancel: &CancelToken) -> Result<(), OutputError> {
    if cancel.is_cancelled() {
        Err(OutputError::Cancelled)
    } else {
        Ok(())
    }
}

/// The edit record of a source. `edit_record` holds the bytes of the photo's
/// whole `.fotella.ini` sidecar as captured at enqueue, and the record is the
/// section keyed by the file name of `src.path`. Empty bytes are the
/// identity record. A record that does not parse is a decode refusal.
fn parse_record(src: &OutputSource) -> Result<StackRecord, OutputError> {
    if src.edit_record.is_empty() {
        return Ok(StackRecord::V2(FloatStack::new()));
    }
    let name = src
        .path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let record = fotella_edit::sidecar::read_record_bytes(&src.edit_record, &name)
        .map_err(|e| decode_error(&src.path, format!("edit record: {e}")))?;
    // The sidecar is the whole folder's. A photo with no section of its own
    // reads as an empty version 1 record, which is the identity and not a
    // version 1 edit, so an unedited photo beside an edited one still prints.
    Ok(match record {
        StackRecord::V1(stack) if stack.ops().is_empty() => StackRecord::V2(FloatStack::new()),
        other => other,
    })
}

/// Read the edit record captured with one output source.
///
/// A loader uses this to select a stored RAW develop recipe before it exposes
/// the linear source to the composer.
pub fn output_record(src: &OutputSource) -> Result<StackRecord, OutputError> {
    parse_record(src)
}

/// Header facts a [`SourceLoader`] gives the output planner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoaderProbe {
    pub width: u32,
    pub height: u32,
    pub retained_bytes: u64,
    pub decode_bytes: u64,
    /// Decode bytes under a version 1 record, or `None` when this loader
    /// does not render version 1 edits on the source. The planner then
    /// refuses that photo with the loader's reason.
    pub v1_decode_bytes: Option<u64>,
}

/// The rendered result of one loaded linear source.
pub enum LinearOutput {
    Image(LeasedImage),
    Tiled(TiledImage),
}

/// A loaded source that can expose a borrowed tile source for one render.
///
/// The callback keeps borrowed RAW frames inside the loader. The composer
/// cannot retain the tile source after the loaded source is dropped.
pub trait LoadedLinear {
    fn retained_bytes(&self) -> u64;

    fn with_tile_source(
        &mut self,
        render: &mut dyn FnMut(&mut dyn TileSource, u64) -> Result<LinearOutput, OutputError>,
    ) -> Result<LinearOutput, OutputError>;
}

/// Supplies path-based sources to the planner and composer.
///
/// The app implements this over its isolated RAW worker. The default loader
/// keeps the existing JPEG, PNG, TIFF and WebP path inside this crate.
pub trait SourceLoader: Send + Sync {
    /// Header facts for one source. The loader gets the whole captured
    /// source, so a stored edit record (a RAW recipe that turns the photo)
    /// can change the planned size.
    fn probe(&self, source: &OutputSource) -> Result<LoaderProbe, OutputError>;

    fn load_linear(
        &self,
        source: &OutputSource,
        governor: &MemoryGovernor,
        cancel: &CancelToken,
    ) -> Result<Box<dyn LoadedLinear>, OutputError>;
}

struct RasterLoaded {
    path: PathBuf,
    decoded: fotella_image::DecodedSource,
}

impl LoadedLinear for RasterLoaded {
    fn retained_bytes(&self) -> u64 {
        self.decoded.leased_bytes()
    }

    fn with_tile_source(
        &mut self,
        render: &mut dyn FnMut(&mut dyn TileSource, u64) -> Result<LinearOutput, OutputError>,
    ) -> Result<LinearOutput, OutputError> {
        let retained = self.decoded.leased_bytes();
        let raster = self
            .decoded
            .raster()
            .ok_or_else(|| decode_error(&self.path, "not an encoded raster"))?;
        let mut tiles = raster
            .tile_source()
            .map_err(|e| image_error(&self.path, e))?;
        render(&mut tiles, retained)
    }
}

/// The built-in encoded-raster loader.
pub struct RasterSourceLoader;

impl SourceLoader for RasterSourceLoader {
    fn probe(&self, source: &OutputSource) -> Result<LoaderProbe, OutputError> {
        let path = source.path.as_path();
        let facts = probe_source_file(path).map_err(|e| image_error(path, e))?;
        if let fotella_image::DeclaredColour::Refused(reason) = &facts.colour {
            return Err(decode_error(path, reason.clone()));
        }
        let pixels = u64::from(facts.width) * u64::from(facts.height);
        let native = u64::from(facts.channels) * (u64::from(facts.bits_per_sample) / 8).max(1);
        let retained = pixels.checked_mul(native).ok_or(OutputError::Memory(
            MemoryError::ArithmeticOverflow {
                context: "source probe bytes",
            },
        ))?;
        let per_pixel = 2 * native
            + if facts.family == SourceFamily::WebP {
                8
            } else {
                0
            };
        let file = std::fs::metadata(path)
            .map_err(|e| OutputError::Io(format!("{}: {e}", path.display())))?
            .len();
        let bytes = |per_pixel: u64| {
            pixels
                .checked_mul(per_pixel)
                .and_then(|v| v.checked_add(file))
                .ok_or(OutputError::Memory(MemoryError::ArithmeticOverflow {
                    context: "source probe decode bytes",
                }))
        };
        Ok(LoaderProbe {
            width: facts.width,
            height: facts.height,
            retained_bytes: retained,
            decode_bytes: bytes(per_pixel)?,
            v1_decode_bytes: Some(bytes(2 * native + 4)?),
        })
    }

    fn load_linear(
        &self,
        source: &OutputSource,
        governor: &MemoryGovernor,
        cancel: &CancelToken,
    ) -> Result<Box<dyn LoadedLinear>, OutputError> {
        check_cancel(cancel)?;
        let decoded = fotella_image::source::decode_source_file_governed(&source.path, governor)
            .map_err(|e| image_error(&source.path, e))?;
        Ok(Box::new(RasterLoaded {
            path: source.path.clone(),
            decoded,
        }))
    }
}

static RASTER_SOURCE_LOADER: RasterSourceLoader = RasterSourceLoader;

/// A buffer of `len` bytes under a lease taken before the buffer exists.
/// The returned vector is empty with capacity at or under the lease. The
/// lease comes first in the pair so that a caller who binds `(lease, buf)`
/// drops the buffer before the lease on every path, error returns included.
pub(crate) fn leased_vec(
    permit: &AdmissionPermit,
    kind: MemoryKind,
    len: usize,
) -> Result<(MemoryLease, Vec<u8>), OutputError> {
    let mut lease = permit.lease(kind, len as u64)?;
    let buffer = Vec::with_capacity(len);
    let capacity = buffer.capacity() as u64;
    if capacity > lease.bytes() {
        lease.upgrade_to(capacity)?;
    }
    Ok((lease, buffer))
}

fn quantise(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

// ---------------------------------------------------------------- planning

/// A header-only view of what one source costs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourcePlan {
    pub source_index: usize,
    pub width: u32,
    pub height: u32,
    /// Native samples the decoded source keeps for the whole render.
    pub retained_bytes: u64,
    /// The decode's lease bound (file bytes plus two native frames).
    pub decode_bytes: u64,
    /// The render's own peak, from the edit planner, excluding the samples.
    pub render_peak_bytes: u64,
    /// The resample's scratch bound, from the longer side of the source.
    pub resample_bytes: u64,
    /// Whether the planner chose tiles.
    pub tiled: bool,
    /// Whether the plan serializes decode and render, which needs an
    /// exclusive permit.
    pub serializes: bool,
    /// The most this source holds at once while it is rendered and resampled.
    pub peak_bytes: u64,
    /// The budget the render was planned under. Rendering plans again under
    /// the same number, so it makes the same decision.
    pub planning_budget_bytes: u64,
}

/// What a document costs, computed from headers before anything is decoded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentPlan {
    /// The job's peak and the stated minimum budget: the largest per-band
    /// total of live slot rasters, plus the band buffer, plus the largest
    /// single-source (or caption) peak.
    pub peak_bytes: u64,
    /// The tightest plan's peak (every source planned at budget 0): the
    /// stated minimum budget. A budget below it is refused before any decode.
    pub minimum_budget_bytes: u64,
    /// `Shared` unless a source's plan serializes decode and render.
    pub mode: AdmissionMode,
    /// The largest per-band total of live slot rasters over all pages.
    pub raster_bytes: u64,
    /// The largest band buffer.
    pub band_bytes: u64,
    /// The largest single-source decode and render peak.
    pub source_bytes: u64,
    /// The largest caption render.
    pub caption_bytes: u64,
    /// Bands over all pages.
    pub bands: u64,
    pub sources: Vec<SourcePlan>,
    page_width_px: u32,
    pages: u64,
}

impl DocumentPlan {
    /// The admission request that reserves exactly the plan.
    pub fn request(&self) -> AdmissionRequest {
        AdmissionRequest {
            peak_bytes: self.peak_bytes,
            mode: self.mode,
        }
    }

    /// The peak of the raster route: the band composer plus one tile buffer,
    /// or the tile buffer plus the streaming encoder once the composer is
    /// gone, whichever is larger.
    pub fn raster_route_bytes(&self, format: ExportFormat) -> u64 {
        let tile = fotella_image::tile_bytes(BAND_ROWS);
        let encode =
            tile + fotella_export::stream_scratch_bytes(format, self.page_width_px) + (1 << 20);
        (self.peak_bytes + tile).max(encode)
    }

    /// The bytes the PDF route adds to [`Self::peak_bytes`]: the publisher's
    /// scratch, the writer's line buffer and offset table, the validator's
    /// working set, and a second publisher-sized scratch for the source hash
    /// recheck that runs while the publisher's is still held.
    pub fn pdf_extra_bytes(&self) -> u64 {
        crate::pdf::pdf_extra_bytes(self.pages as usize)
    }

    /// The admission request for the PDF route.
    pub fn pdf_request(&self) -> AdmissionRequest {
        AdmissionRequest {
            peak_bytes: self.peak_bytes + self.pdf_extra_bytes(),
            mode: self.mode,
        }
    }

    /// The stated minimum budget for the PDF route: the tightest plan plus
    /// [`Self::pdf_extra_bytes`].
    pub fn pdf_minimum_budget_bytes(&self) -> u64 {
        self.minimum_budget_bytes + self.pdf_extra_bytes()
    }

    /// The admission request for the raster route.
    pub fn raster_request(&self, format: ExportFormat) -> AdmissionRequest {
        AdmissionRequest {
            peak_bytes: self.raster_route_bytes(format),
            mode: self.mode,
        }
    }
}

/// Reserve a document's plan on `governor`. A governor below the plan refuses
/// with [`OutputError::Memory`] before anything is decoded.
pub fn admit_document(
    governor: &MemoryGovernor,
    plan: &DocumentPlan,
    cancel: &CancelToken,
) -> Result<AdmissionPermit, OutputError> {
    Ok(governor.admit(plan.request(), cancel)?)
}

/// Admit `request` on `governor`. A shortfall is [`OutputError::Memory`] and
/// nothing has been decoded.
pub(crate) fn admit_plan(
    governor: &MemoryGovernor,
    request: AdmissionRequest,
    cancel: &CancelToken,
) -> Result<AdmissionPermit, OutputError> {
    Ok(governor.admit(request, cancel)?)
}

/// A tile source that only reports its size, for planning from a header.
struct HeaderSource {
    width: u32,
    height: u32,
}

impl TileSource for HeaderSource {
    fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn scratch_bytes(&self, _edge: u32) -> Result<u64, TiledImageError> {
        Ok(CONVERSION_SCRATCH_BYTES)
    }

    fn fill_tile(
        &mut self,
        _edge: u32,
        _tx: u32,
        _ty: u32,
        _interior_w: usize,
        _interior_h: usize,
        _tile: &mut [[f32; 4]],
    ) -> Result<(), TiledImageError> {
        Ok(())
    }
}

/// The edit planner's decision for one source under `planning_budget`, the
/// budget its [`SourcePlan`] records. Planning and rendering both call this
/// with that number, so they agree.
fn plan_render(
    path: &Path,
    record: &StackRecord,
    source: &dyn TileSource,
    retained_bytes: u64,
    planning_budget: u64,
) -> Result<PressureDecision, OutputError> {
    let governor = MemoryGovernor::new(planning_budget)?;
    let measured = fotella_core::free_disk_bytes(&std::env::temp_dir());
    let work = FloatWork {
        record,
        source,
        retained_bytes,
        interactive: false,
        export: None,
        available_temporary_bytes: measured.unwrap_or(0),
    };
    plan_float_work(&work, &governor).map_err(|e| match e {
        EditError::Memory(m) => OutputError::Memory(fotella_core::disk_refusal(measured, m)),
        other => edit_error(path, other),
    })
}

/// The bytes a resample holds besides the picture and the destination: two
/// float rows, for a tiled frame one more row and a column strip, the
/// horizontal tap tables, the colour conversion rows and the vertical taps.
/// `row_len` is the longest rotated row, `cols` the destination columns and
/// `v_taps` the most vertical taps for one destination row. Planning calls
/// this with the largest values a document can reach and the resample with
/// its own, so the plan is never below the run.
fn resample_scratch_bytes(row_len: u64, src_w: u64, tiled: bool, cols: u64, v_taps: u64) -> u64 {
    let rows = 2 * row_len * 16;
    let frame = if tiled {
        src_w * 16 + RESAMPLE_STRIP_BYTES
    } else {
        0
    };
    let tables = cols * 16 + (row_len + 2 * cols + 8) * 4;
    let convert = cols * 24;
    let vertical = (v_taps + 4) * 8;
    rows + frame + tables + convert + vertical + SCRATCH_SLACK_BYTES
}

fn caption_strip_px(caption: bool, rect: PxRect, dpi: u32) -> u32 {
    if !caption {
        return 0;
    }
    let want = (f64::from(CAPTION_HEIGHT_PT) * f64::from(dpi) / 72.0).round() as u32;
    want.min(rect.h / 2)
}

/// The caption strip of `slot`: all of a header slot, else the usual strip.
fn slot_strip_px(slot: &crate::layout::PlacementSlot, rect: PxRect, dpi: u32) -> u32 {
    if slot.is_header() {
        rect.h
    } else {
        caption_strip_px(slot.caption.is_some(), rect, dpi)
    }
}

fn caption_render_bytes(width: u32, strip_h: u32) -> u64 {
    let n = u64::from(width) * u64::from(strip_h);
    17 * n + 24 * u64::from(width) + (64 << 10)
}

fn used_sources(doc: &LayoutDocument, sources: &OutputSources) -> Result<Vec<usize>, OutputError> {
    let mut used = Vec::new();
    for page in &doc.pages {
        for slot in page.slots.iter().filter(|s| !s.is_header()) {
            if slot.source_index >= sources.0.len() {
                return Err(OutputError::LayoutBounds(format!(
                    "slot names source {} of {}",
                    slot.source_index,
                    sources.0.len()
                )));
            }
            used.push(slot.source_index);
        }
    }
    used.sort_unstable();
    used.dedup();
    Ok(used)
}

/// What a plan is computed against.
#[derive(Clone, Copy)]
enum Basis {
    /// A governor of this budget; a job uses at most three quarters of it, so
    /// the rest stays for other jobs.
    Governor(u64),
    /// A permit of this peak, all of which the job may use.
    Permit(u64),
    /// Budget 0: the tightest plan.
    Minimum,
}

struct Geometry {
    raster_bytes: u64,
    band_bytes: u64,
    caption_bytes: u64,
    bands: u64,
    max_cols: u64,
    page_width: u32,
    pages: u64,
}

struct Probe {
    index: usize,
    width: u32,
    height: u32,
    retained: u64,
    decode_bytes: u64,
    record: StackRecord,
}

fn geometry(doc: &LayoutDocument) -> Geometry {
    let mut g = Geometry {
        raster_bytes: 0,
        band_bytes: 0,
        caption_bytes: 0,
        bands: 0,
        max_cols: 1,
        page_width: 0,
        pages: doc.pages.len() as u64,
    };
    for page in &doc.pages {
        let (pw, ph) = page_px(page.width_pt, page.height_pt, doc.dpi);
        g.page_width = g.page_width.max(pw);
        let rects: Vec<PxRect> = page
            .slots
            .iter()
            .map(|s| slot_px_rect(doc.margins, s.rect_pt, doc.dpi, (pw, ph)))
            .collect();
        for (slot, rect) in page.slots.iter().zip(&rects) {
            g.max_cols = g.max_cols.max(u64::from(rect.w));
            let strip = slot_strip_px(slot, *rect, doc.dpi);
            if strip > 0 {
                g.caption_bytes = g.caption_bytes.max(caption_render_bytes(rect.w, strip));
            }
        }
        for band in 0..ph.div_ceil(BAND_ROWS) {
            let top = band * BAND_ROWS;
            let bottom = (top + BAND_ROWS).min(ph);
            g.bands += 1;
            g.band_bytes = g
                .band_bytes
                .max(u64::from(pw) * u64::from(bottom - top) * 3);
            let live: u64 = rects
                .iter()
                .filter(|r| r.w > 0 && r.h > 0 && r.y < bottom && r.y + r.h > top)
                .map(|r| u64::from(r.w) * u64::from(r.h) * 3)
                .sum();
            g.raster_bytes = g.raster_bytes.max(live);
        }
    }
    g
}

fn probe_sources(
    sources: &OutputSources,
    used: &[usize],
    loader: &dyn SourceLoader,
) -> Result<Vec<Probe>, OutputError> {
    let mut out = Vec::with_capacity(used.len());
    for &index in used {
        let src = &sources.0[index];
        let record = parse_record(src)?;
        let facts = loader.probe(src)?;
        out.push(Probe {
            index,
            width: facts.width,
            height: facts.height,
            retained: facts.retained_bytes,
            decode_bytes: match (&record, facts.v1_decode_bytes) {
                (StackRecord::V1(_), Some(bytes)) => bytes,
                (StackRecord::V1(_), None) => {
                    return Err(decode_error(
                        &src.path,
                        "version 1 edits on a RAW photo are not rendered; only an unedited RAW or a version 2 or 3 record prints",
                    ));
                }
                _ => facts.decode_bytes,
            },
            record,
        });
    }
    Ok(out)
}

/// The plan of a version 1 source, the same bounds the run leases: the decode
/// lease (`decode_file_governed`: twice the native size plus four bytes a
/// pixel, plus the file); then the shrunk RGBA8 with the renderer's op-aware
/// peak (`plan_v1_apply`, which `apply_v1_export_governed` leases); then the
/// retained output frame with the linear frame (`render_v1` holds both: the
/// RGBA8 render and the sixteen-byte-a-pixel linear image); then the linear
/// frame with the resample. The render peak and the retained frame both come
/// from the stack, so a tone-only stack plans a fraction of what a blur stack
/// plans. A render whose output outgrows the frame's share is refused by its
/// lease at run time.
fn v1_source_plan(g: &Geometry, probe: &Probe) -> Result<SourcePlan, OutputError> {
    let overflow = || {
        OutputError::Memory(MemoryError::ArithmeticOverflow {
            context: "version 1 plan bytes",
        })
    };
    let rgba = u64::from(probe.width)
        .checked_mul(u64::from(probe.height))
        .and_then(|p| p.checked_mul(4))
        .ok_or_else(overflow)?;
    let StackRecord::V1(stack) = &probe.record else {
        return Err(overflow());
    };
    // The decoded frame may be the transpose of the probed one (EXIF turn), so
    // plan both orientations and keep the worse of each term.
    let mut render = 0u64;
    let mut frame = 0u64;
    let mut retained_out = 0u64;
    for (w, h) in [(probe.width, probe.height), (probe.height, probe.width)] {
        let plan = fotella_edit::render::plan_v1_apply(stack, w, h)?;
        render = render.max(plan.peak_bytes);
        retained_out = retained_out.max(plan.output_bytes);
        let linear = plan.output_bytes.checked_mul(4).ok_or_else(overflow)?;
        frame = frame.max(linear);
    }
    let long_side = u64::from(probe.width.max(probe.height));
    let resample = resample_scratch_bytes(long_side, long_side, false, g.max_cols, long_side + 3);
    let peak = probe
        .decode_bytes
        .max(rgba.checked_add(render).ok_or_else(overflow)?)
        .max(retained_out.checked_add(frame).ok_or_else(overflow)?)
        .max(frame.checked_add(resample).ok_or_else(overflow)?);
    Ok(SourcePlan {
        source_index: probe.index,
        width: probe.width,
        height: probe.height,
        retained_bytes: rgba,
        decode_bytes: probe.decode_bytes,
        render_peak_bytes: render,
        resample_bytes: resample,
        tiled: false,
        serializes: false,
        peak_bytes: peak,
        planning_budget_bytes: peak,
    })
}

fn assemble(
    g: &Geometry,
    probes: &[Probe],
    sources: &OutputSources,
    basis: Basis,
) -> Result<DocumentPlan, OutputError> {
    let others = g.raster_bytes + g.band_bytes;
    let mut plans = Vec::with_capacity(probes.len());
    let mut source_bytes = 0u64;
    let mut serializes = false;
    for probe in probes {
        let floor = probe.retained.saturating_add(SOURCE_RENDER_FLOOR_BYTES);
        let budget = match basis {
            Basis::Minimum => floor,
            Basis::Governor(b) => (b / 4 * 3).saturating_sub(others).max(floor),
            Basis::Permit(p) => p.saturating_sub(others).max(floor),
        };
        // A version 1 record renders through the export's byte renderer, which
        // is one contiguous pass with a known conservative peak.
        if matches!(probe.record, StackRecord::V1(_)) {
            let plan = v1_source_plan(g, probe)?;
            source_bytes = source_bytes.max(plan.peak_bytes);
            plans.push(plan);
            continue;
        }
        // `probe_source_file` reports the stored size, and a decoded JPEG may
        // be turned by its EXIF orientation (and a Rotate record turns any
        // source), so the frame the render sees may be the transpose of what
        // is probed here. Plan both and keep the worse of each term; every
        // width-dependent term uses the longer side. The plan is then never
        // below the run, whichever way the frame comes out.
        let path = &sources.0[probe.index].path;
        let mut decision_peak = 0u64;
        let mut tiled = false;
        let mut serialize = false;
        for (width, height) in [(probe.width, probe.height), (probe.height, probe.width)] {
            let header = HeaderSource { width, height };
            let d = plan_render(path, &probe.record, &header, probe.retained, budget)?;
            decision_peak = decision_peak.max(d.peak_bytes);
            tiled |= matches!(d.path, fotella_core::PixelPath::Tiled { .. });
            serialize |= d.steps.contains(&PressureStep::SerializeDecodeAndRender);
        }
        serializes |= serialize;
        let long_side = u64::from(probe.width.max(probe.height));
        let resample =
            resample_scratch_bytes(long_side, long_side, tiled, g.max_cols, long_side + 3);
        let peak = probe
            .decode_bytes
            .max(probe.retained + decision_peak)
            .max(decision_peak + resample);
        source_bytes = source_bytes.max(peak);
        plans.push(SourcePlan {
            source_index: probe.index,
            width: probe.width,
            height: probe.height,
            retained_bytes: probe.retained,
            decode_bytes: probe.decode_bytes,
            render_peak_bytes: decision_peak,
            resample_bytes: resample,
            tiled,
            serializes: serialize,
            peak_bytes: peak,
            planning_budget_bytes: budget,
        });
    }
    let peak_bytes = others + source_bytes.max(g.caption_bytes);
    Ok(DocumentPlan {
        peak_bytes,
        minimum_budget_bytes: peak_bytes,
        mode: if serializes {
            AdmissionMode::Exclusive
        } else {
            AdmissionMode::Shared
        },
        raster_bytes: g.raster_bytes,
        band_bytes: g.band_bytes,
        source_bytes,
        caption_bytes: g.caption_bytes,
        bands: g.bands,
        sources: plans,
        page_width_px: g.page_width,
        pages: g.pages,
    })
}

fn refused(requested: u64, budget: u64) -> OutputError {
    OutputError::Memory(MemoryError::BudgetExceeded {
        requested_bytes: requested,
        active_bytes: 0,
        budget_bytes: budget,
    })
}

/// Plan against `basis`, falling back to the tightest plan when the plan for
/// the basis would exceed `limit`. The tightest plan over `limit` is refused.
fn plan_on(
    doc: &LayoutDocument,
    sources: &OutputSources,
    basis: Basis,
    limit: u64,
    loader: &dyn SourceLoader,
) -> Result<DocumentPlan, OutputError> {
    check_document(doc, MAX_COLLAGE_INPUTS)?;
    let used = used_sources(doc, sources)?;
    let g = geometry(doc);
    let probes = probe_sources(sources, &used, loader)?;
    let minimum = assemble(&g, &probes, sources, Basis::Minimum)?;
    if minimum.peak_bytes > limit {
        return Err(refused(minimum.peak_bytes, limit));
    }
    let mut plan = assemble(&g, &probes, sources, basis)?;
    if plan.peak_bytes > limit {
        plan = minimum.clone();
    }
    plan.minimum_budget_bytes = minimum.peak_bytes;
    Ok(plan)
}

/// Plan a document for a governor of `budget_bytes` from headers alone:
/// nothing is decoded and no pixel is allocated.
///
/// Each source is planned under `max(budget * 3 / 4 - rasters - band,
/// samples + SOURCE_RENDER_FLOOR_BYTES)`, so a job leaves a quarter of the
/// budget to others, and a photo that fits contiguous renders contiguous.
/// `peak_bytes` is that plan and never exceeds `budget_bytes`;
/// `minimum_budget_bytes` is the tightest plan. A budget below the minimum,
/// a source that cannot be probed, a refused profile or an unreadable edit
/// record is refused here.
pub fn plan_document(
    doc: &LayoutDocument,
    sources: &OutputSources,
    budget_bytes: u64,
) -> Result<DocumentPlan, OutputError> {
    plan_document_with_loader(doc, sources, budget_bytes, &RASTER_SOURCE_LOADER)
}

/// [`plan_document`] through a caller-supplied path loader.
pub fn plan_document_with_loader(
    doc: &LayoutDocument,
    sources: &OutputSources,
    budget_bytes: u64,
    loader: &dyn SourceLoader,
) -> Result<DocumentPlan, OutputError> {
    plan_on(
        doc,
        sources,
        Basis::Governor(budget_bytes),
        budget_bytes,
        loader,
    )
}

/// The plan for a permit that is already held: all of `permit_peak` is
/// available to the job.
fn plan_for_permit(
    doc: &LayoutDocument,
    sources: &OutputSources,
    permit_peak: u64,
    loader: &dyn SourceLoader,
) -> Result<DocumentPlan, OutputError> {
    plan_on(
        doc,
        sources,
        Basis::Permit(permit_peak),
        permit_peak,
        loader,
    )
}

// ------------------------------------------------------------------ bands

/// One composed band: RGB8 rows (3 bytes per pixel, in the document's output
/// profile) and the lease that covers them.
pub struct LeasedBand {
    pub page_index: usize,
    pub band_index: u32,
    /// First page row of the band.
    pub first_row: u32,
    pub width: u32,
    pub rows: u32,
    rgb: Vec<u8>,
    lease: MemoryLease,
}

impl LeasedBand {
    /// `width * rows * 3` bytes, row-major.
    pub fn rgb(&self) -> &[u8] {
        &self.rgb
    }

    /// Bytes the lease holds. It covers [`Self::capacity_bytes`].
    pub fn leased_bytes(&self) -> u64 {
        self.lease.bytes()
    }

    /// Bytes the buffer has allocated.
    pub fn capacity_bytes(&self) -> usize {
        self.rgb.capacity()
    }
}

impl std::fmt::Debug for LeasedBand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LeasedBand")
            .field("page_index", &self.page_index)
            .field("band_index", &self.band_index)
            .field("first_row", &self.first_row)
            .field("width", &self.width)
            .field("rows", &self.rows)
            .field("leased_bytes", &self.lease.bytes())
            .finish()
    }
}

/// Times the composer measured, for the cancellation bound and the
/// wait-bound repricing in the contract (section 6).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ComposeStats {
    pub bands: u64,
    pub photos: u64,
    pub longest_band: Duration,
    pub longest_photo: Duration,
}

/// What a finished composer reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ComposeSummary {
    /// The governor's high-water mark of leased bytes under the permit.
    pub peak_leased_bytes: u64,
    pub stats: ComposeStats,
}

struct CachedRaster {
    slot: usize,
    rect: PxRect,
    rgb: Vec<u8>,
    _lease: MemoryLease,
}

/// A rendered picture, before it is resampled.
enum Frame {
    Image(LeasedImage),
    Tiled(TiledImage),
}

impl Frame {
    fn dims(&self) -> (u32, u32) {
        match self {
            Frame::Image(i) => (i.image().width(), i.image().height()),
            Frame::Tiled(t) => (t.width(), t.height()),
        }
    }
}

/// Yields the bands of a document in page and band order.
pub struct BandComposer<'a> {
    doc: &'a LayoutDocument,
    sources: &'a OutputSources,
    permit: &'a AdmissionPermit,
    loader: &'a dyn SourceLoader,
    used: Vec<usize>,
    /// Source index to the budget its render was planned under.
    budgets: std::collections::HashMap<usize, u64>,
    to_output: Transform,
    background: [u8; 3],
    background_linear: [f32; 3],
    page: usize,
    band: u32,
    cache_page: usize,
    cache: Vec<CachedRaster>,
    stats: ComposeStats,
}

impl<'a> BandComposer<'a> {
    /// Create a composer for a permit that is already held. The document is
    /// planned for that permit, and a permit below the plan (or a shared
    /// permit for a plan that needs an exclusive one) is refused before any
    /// source is decoded. See [`Self::with_plan`] to use a plan made earlier.
    pub fn new(
        doc: &'a LayoutDocument,
        sources: &'a OutputSources,
        permit: &'a AdmissionPermit,
    ) -> Result<Self, OutputError> {
        Self::new_with_loader(doc, sources, permit, &RASTER_SOURCE_LOADER)
    }

    /// Create a composer through a caller-supplied path loader.
    pub fn new_with_loader(
        doc: &'a LayoutDocument,
        sources: &'a OutputSources,
        permit: &'a AdmissionPermit,
        loader: &'a dyn SourceLoader,
    ) -> Result<Self, OutputError> {
        let plan = plan_for_permit(doc, sources, permit.peak_bytes(), loader)?;
        Self::with_plan_and_loader(doc, sources, permit, &plan, loader)
    }

    /// Create a composer that renders every source under the decision `plan`
    /// recorded, the plan the permit was admitted from.
    pub fn with_plan(
        doc: &'a LayoutDocument,
        sources: &'a OutputSources,
        permit: &'a AdmissionPermit,
        plan: &DocumentPlan,
    ) -> Result<Self, OutputError> {
        Self::with_plan_and_loader(doc, sources, permit, plan, &RASTER_SOURCE_LOADER)
    }

    /// [`Self::with_plan`] through a caller-supplied path loader.
    pub fn with_plan_and_loader(
        doc: &'a LayoutDocument,
        sources: &'a OutputSources,
        permit: &'a AdmissionPermit,
        plan: &DocumentPlan,
        loader: &'a dyn SourceLoader,
    ) -> Result<Self, OutputError> {
        if permit.peak_bytes() < plan.peak_bytes {
            return Err(refused(plan.peak_bytes, permit.peak_bytes()));
        }
        if plan.mode == AdmissionMode::Exclusive && permit.mode() != AdmissionMode::Exclusive {
            return Err(OutputError::LayoutBounds(
                "a source needs the tiled path, which needs an exclusive permit".into(),
            ));
        }
        let mut composer = Self::new_unchecked_with_loader(doc, sources, permit, loader)?;
        composer.budgets = plan
            .sources
            .iter()
            .map(|s| (s.source_index, s.planning_budget_bytes))
            .collect();
        Ok(composer)
    }

    /// [`Self::new`] without the plan check, so a test can drive a permit
    /// that is too small and watch the leases refuse.
    #[cfg(test)]
    pub(crate) fn new_unchecked(
        doc: &'a LayoutDocument,
        sources: &'a OutputSources,
        permit: &'a AdmissionPermit,
    ) -> Result<Self, OutputError> {
        Self::new_unchecked_with_loader(doc, sources, permit, &RASTER_SOURCE_LOADER)
    }

    fn new_unchecked_with_loader(
        doc: &'a LayoutDocument,
        sources: &'a OutputSources,
        permit: &'a AdmissionPermit,
        loader: &'a dyn SourceLoader,
    ) -> Result<Self, OutputError> {
        check_document(doc, MAX_COLLAGE_INPUTS)?;
        let used = used_sources(doc, sources)?;
        for &i in &used {
            parse_record(&sources.0[i])?;
        }
        let profile = Profile::builtin(doc.profile.builtin_profile());
        let to_output = Transform::from_working(profile).map_err(|e| {
            OutputError::Io(format!("colour transform to {}: {e}", doc.profile.token()))
        })?;
        let to_linear = Transform::to_working(profile)
            .map_err(|e| OutputError::Io(format!("colour transform from the output: {e}")))?;
        let bg = doc.background_rgba8;
        let background = [bg[0], bg[1], bg[2]];
        let linear = to_linear
            .convert_rgb(&[[
                f32::from(bg[0]) / 255.0,
                f32::from(bg[1]) / 255.0,
                f32::from(bg[2]) / 255.0,
            ]])
            .map_err(|e| OutputError::Io(format!("background colour: {e}")))?;
        Ok(Self {
            doc,
            sources,
            permit,
            loader,
            used,
            budgets: std::collections::HashMap::new(),
            to_output,
            background,
            background_linear: linear[0],
            page: 0,
            band: 0,
            cache_page: 0,
            cache: Vec::new(),
            stats: ComposeStats::default(),
        })
    }

    pub fn stats(&self) -> ComposeStats {
        self.stats
    }

    /// The high-water mark of leased bytes under the permit so far.
    pub fn peak_leased_bytes(&self) -> u64 {
        self.permit.governor().snapshot().peak_bytes
    }

    fn page_size(&self, page: usize) -> (u32, u32) {
        let p = &self.doc.pages[page];
        page_px(p.width_pt, p.height_pt, self.doc.dpi)
    }

    /// The next band in page and band order, or `None` after the last.
    pub fn next_band(&mut self, cancel: &CancelToken) -> Result<Option<LeasedBand>, OutputError> {
        if self.page >= self.doc.pages.len() {
            return Ok(None);
        }
        let band = self.render_band(self.page, self.band, cancel)?;
        let (_, ph) = self.page_size(self.page);
        self.band += 1;
        if self.band >= ph.div_ceil(BAND_ROWS) {
            self.page += 1;
            self.band = 0;
        }
        Ok(Some(band))
    }

    /// Recheck every source the document uses: the stat and file key before
    /// each band (contract section 5).
    fn check_sources(&self) -> Result<(), OutputError> {
        for &i in &self.used {
            let src = &self.sources.0[i];
            let stat = match stat_source(&src.path) {
                Ok(stat) => stat,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(changed(src)),
                Err(e) => return Err(OutputError::Io(format!("{}: {e}", src.path.display()))),
            };
            if stat != src.stat {
                return Err(changed(src));
            }
            match file_key(&src.path) {
                Ok(key) if key == src.file_key => {}
                Ok(_) => return Err(changed(src)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(changed(src)),
                Err(e) => return Err(OutputError::Io(format!("{}: {e}", src.path.display()))),
            }
        }
        Ok(())
    }

    fn render_band(
        &mut self,
        page: usize,
        band: u32,
        cancel: &CancelToken,
    ) -> Result<LeasedBand, OutputError> {
        check_cancel(cancel)?;
        let started = Instant::now();
        self.check_sources()?;
        let permit = self.permit;
        let mut unit = permit.unit(cancel)?;
        if self.cache_page != page {
            self.cache.clear();
            self.cache_page = page;
        }
        let (pw, ph) = self.page_size(page);
        let first_row = band * BAND_ROWS;
        if first_row >= ph {
            return Err(OutputError::LayoutBounds(format!(
                "band {band} is past page {page}"
            )));
        }
        let rows = BAND_ROWS.min(ph - first_row);
        let last_row = first_row + rows;
        self.cache.retain(|r| r.rect.y + r.rect.h > first_row);

        let slot_count = self.doc.pages[page].slots.len();
        for slot in 0..slot_count {
            let rect = slot_px_rect(
                self.doc.margins,
                self.doc.pages[page].slots[slot].rect_pt,
                self.doc.dpi,
                (pw, ph),
            );
            let crosses =
                rect.w > 0 && rect.h > 0 && rect.y < last_row && rect.y + rect.h > first_row;
            if !crosses || self.cache.iter().any(|r| r.slot == slot) {
                continue;
            }
            check_cancel(cancel)?;
            let raster = self.build_raster(page, slot, rect, cancel)?;
            self.cache.push(raster);
            unit.yield_unit(cancel)?;
        }

        check_cancel(cancel)?;
        let len = pw as usize * rows as usize * 3;
        let (lease, mut rgb) = leased_vec(permit, MemoryKind::CpuPixels, len)?;
        rgb.resize(len, 0);
        for px in rgb.as_chunks_mut::<3>().0 {
            px.copy_from_slice(&self.background);
        }
        // Slot order is draw order, so a later slot paints over an earlier one.
        let mut order: Vec<&CachedRaster> = self.cache.iter().collect();
        order.sort_by_key(|r| r.slot);
        for r in order {
            let top = r.rect.y.max(first_row);
            let bottom = (r.rect.y + r.rect.h).min(last_row);
            for y in top..bottom {
                let src_start = ((y - r.rect.y) as usize * r.rect.w as usize) * 3;
                let dst_start = ((y - first_row) as usize * pw as usize + r.rect.x as usize) * 3;
                let n = r.rect.w as usize * 3;
                rgb[dst_start..dst_start + n].copy_from_slice(&r.rgb[src_start..src_start + n]);
            }
        }
        self.stats.bands += 1;
        self.stats.longest_band = self.stats.longest_band.max(started.elapsed());
        Ok(LeasedBand {
            page_index: page,
            band_index: band,
            first_row,
            width: pw,
            rows,
            rgb,
            lease,
        })
    }

    /// Render one slot into a raster of its pixel rectangle.
    fn build_raster(
        &mut self,
        page: usize,
        slot_index: usize,
        rect: PxRect,
        cancel: &CancelToken,
    ) -> Result<CachedRaster, OutputError> {
        let started = Instant::now();
        let permit = self.permit;
        let doc = self.doc;
        let slot = &doc.pages[page].slots[slot_index];
        let len = rect.w as usize * rect.h as usize * 3;
        let (lease, mut rgb) = leased_vec(permit, MemoryKind::CpuPixels, len)?;
        rgb.resize(len, 0);
        for px in rgb.as_chunks_mut::<3>().0 {
            px.copy_from_slice(&self.background);
        }
        let strip = slot_strip_px(slot, rect, self.doc.dpi);
        let area_h = rect.h - strip;
        if area_h > 0 {
            let frame = self.render_source(slot.source_index, cancel)?;
            self.resample_into(
                &mut rgb,
                rect.w,
                area_h,
                &frame,
                slot.rotation_quarter_turns % 4,
                slot.fit,
                cancel,
            )?;
            drop(frame);
        }
        if let (Some(text), true) = (slot.caption.as_deref(), strip > 0) {
            let at = (rect.h - strip) as usize * rect.w as usize * 3;
            self.render_caption(&mut rgb[at..], rect.w, strip, text)?;
        }
        self.stats.photos += 1;
        self.stats.longest_photo = self.stats.longest_photo.max(started.elapsed());
        Ok(CachedRaster {
            slot: slot_index,
            rect,
            rgb,
            _lease: lease,
        })
    }

    /// Decode one source and run it through the edit executor under the job's
    /// permit. The decoded samples are released before this returns.
    fn render_source(&self, index: usize, cancel: &CancelToken) -> Result<Frame, OutputError> {
        let src = &self.sources.0[index];
        let record = parse_record(src)?;
        if let StackRecord::V1(stack) = &record {
            return self.render_v1(src, stack, cancel);
        }
        let mut loaded = self
            .loader
            .load_linear(src, self.permit.governor(), cancel)?;
        let budget = self.budgets.get(&index).copied().unwrap_or_else(|| {
            loaded
                .retained_bytes()
                .saturating_add(SOURCE_RENDER_FLOOR_BYTES)
        });
        let mut render = |tiles: &mut dyn TileSource, retained: u64| {
            let plan = plan_render(&src.path, &record, tiles, retained, budget)?;
            let (w, h) = tiles.dimensions();
            let headroom = self.permit.peak_bytes();
            if plan.peak_bytes + retained > headroom {
                return Err(refused(plan.peak_bytes + retained, headroom));
            }
            debug_assert!(w > 0 && h > 0);
            check_cancel(cancel)?;
            let done = execute_plan_admitted(
                &record,
                &plan,
                tiles,
                0,
                self.permit,
                None,
                &Backends::cpu(),
                cancel,
            )
            .map_err(|e| admitted_error(&src.path, e))?;
            match done.output {
                Output::Image(image) => Ok(LinearOutput::Image(image)),
                Output::Tiled(tiled) => Ok(LinearOutput::Tiled(tiled)),
                Output::Exported(_) => {
                    Err(decode_error(&src.path, "the render produced an export"))
                }
            }
        };
        match loaded.with_tile_source(&mut render)? {
            LinearOutput::Image(image) => Ok(Frame::Image(image)),
            LinearOutput::Tiled(tiled) => Ok(Frame::Tiled(tiled)),
        }
    }

    /// Render a version 1 record with the calls the export makes, so the frame
    /// holds the export's bytes. Not migrated: the float renderer differs. All
    /// of it draws on the permit: its child governor refuses what does not fit.
    fn render_v1(
        &self,
        src: &OutputSource,
        stack: &EditStack,
        cancel: &CancelToken,
    ) -> Result<Frame, OutputError> {
        let (decoded, decode_lease) =
            fotella_image::decode_file_governed(&src.path, self.permit.governor())
                .map_err(|e| image_error(&src.path, e))?;
        check_cancel(cancel)?;
        let source_id = fotella_edit::source_fingerprint(&src.path).unwrap_or(0);
        let render = fotella_edit::render::apply_v1_export_governed(
            stack,
            decoded.width,
            decoded.height,
            &decoded.rgba,
            source_id,
            self.permit.governor(),
        )
        .map_err(|e| match e {
            V1RenderError::Refused { cause, .. } | V1RenderError::Memory(cause) => {
                OutputError::Memory(cause)
            }
            V1RenderError::Wait(reason) => decode_error(&src.path, reason),
        })?;
        drop(decoded);
        drop(decode_lease);
        check_cancel(cancel)?;
        let frame_bytes = u64::from(render.width) * u64::from(render.height) * 16;
        let lease = self.permit.lease(MemoryKind::CpuPixels, frame_bytes)?;
        let image = LinearImage::from_srgb8(render.width, render.height, &render.rgba)
            .map_err(|e| decode_error(&src.path, format!("version 1 frame: {e}")))?;
        Ok(Frame::Image(LeasedImage::new(image, lease)))
    }

    /// Resample `frame` into the top `area_h` rows of an `stride`-wide RGB8
    /// raster: the picture is turned by `turns` quarter turns, fitted, area
    /// averaged down or bilinear up in linear light, composited over the
    /// background and converted to the output profile.
    #[allow(clippy::too_many_arguments)]
    fn resample_into(
        &self,
        raster: &mut [u8],
        stride: u32,
        area_h: u32,
        frame: &Frame,
        turns: u8,
        fit: FitMode,
        cancel: &CancelToken,
    ) -> Result<(), OutputError> {
        let (fw, fh) = frame.dims();
        let (rw, rh) = if turns % 2 == 1 { (fh, fw) } else { (fw, fh) };
        let (ox, oy, w, h) = fit_px(stride, area_h, rw, rh, fit);
        let i0 = (-ox).max(0) as u32;
        let i1 = (i64::from(w))
            .min(i64::from(stride) - ox)
            .max(i64::from(i0)) as u32;
        let j0 = (-oy).max(0) as u32;
        let j1 = (i64::from(h))
            .min(i64::from(area_h) - oy)
            .max(i64::from(j0)) as u32;
        let cols = (i1 - i0) as usize;
        if cols == 0 || j1 == j0 {
            return Ok(());
        }
        let tiled = matches!(frame, Frame::Tiled(_));
        // The one tap vector serves both directions: columns need `rw / w`
        // taps each, rows `rh / h`.
        let v_taps = u64::from((rw / w).max(rh / h)) + 3;
        let scratch =
            resample_scratch_bytes(u64::from(rw), u64::from(fw), tiled, cols as u64, v_taps);
        let _lease = self.permit.lease(MemoryKind::CpuScratch, scratch)?;

        let mut acc: Vec<[f32; 4]> = vec![[0.0; 4]; rw as usize];
        let mut tmp: Vec<[f32; 4]> = vec![[0.0; 4]; rw as usize];
        let mut first: Vec<u32> = Vec::with_capacity(cols);
        let mut count: Vec<u32> = Vec::with_capacity(cols);
        let mut weights: Vec<f32> = Vec::with_capacity(rw as usize + 2 * cols + 8);
        let mut vertical: Vec<(u32, f32)> = Vec::with_capacity(v_taps as usize + 4);
        let mut flat_in: Vec<f32> = vec![0.0; cols * 3];
        let mut flat_out: Vec<f32> = vec![0.0; cols * 3];
        let (vertical_cap, weights_cap) = (vertical.capacity(), weights.capacity());
        let mut rows = RowSource::new(frame, turns);

        for i in i0..i1 {
            vertical.clear();
            taps(rw, w, i, &mut vertical);
            first.push(vertical.first().map_or(0, |t| t.0));
            count.push(vertical.len() as u32);
            weights.extend(vertical.iter().map(|t| t.1));
        }
        // Nothing above may have outgrown its lease.
        if vertical.capacity() != vertical_cap || weights.capacity() != weights_cap {
            return Err(OutputError::Memory(MemoryError::ArithmeticOverflow {
                context: "a resample tap table outgrew its lease",
            }));
        }
        let mut offsets: Vec<usize> = Vec::with_capacity(cols);
        let mut at = 0usize;
        for &c in &count {
            offsets.push(at);
            at += c as usize;
        }

        let bg = self.background_linear;
        for j in j0..j1 {
            if j % 8 == 0 {
                check_cancel(cancel)?;
            }
            vertical.clear();
            taps(rh, h, j, &mut vertical);
            if vertical.capacity() != vertical_cap {
                return Err(OutputError::Memory(MemoryError::ArithmeticOverflow {
                    context: "the vertical tap vector outgrew its lease",
                }));
            }
            acc.fill([0.0; 4]);
            for &(ry, wy) in &vertical {
                rows.fill(ry, &mut tmp)?;
                for (a, p) in acc.iter_mut().zip(tmp.iter()) {
                    let alpha = p[3] * wy;
                    a[0] += p[0] * alpha;
                    a[1] += p[1] * alpha;
                    a[2] += p[2] * alpha;
                    a[3] += alpha;
                }
            }
            for k in 0..cols {
                let mut s = [0.0f32; 4];
                let base = first[k] as usize;
                for t in 0..count[k] as usize {
                    let wx = weights[offsets[k] + t];
                    let q = &acc[base + t];
                    s[0] += wx * q[0];
                    s[1] += wx * q[1];
                    s[2] += wx * q[2];
                    s[3] += wx * q[3];
                }
                let open = 1.0 - s[3].clamp(0.0, 1.0);
                flat_in[k * 3] = s[0] + bg[0] * open;
                flat_in[k * 3 + 1] = s[1] + bg[1] * open;
                flat_in[k * 3 + 2] = s[2] + bg[2] * open;
            }
            self.to_output
                .convert_flat(&flat_in, &mut flat_out)
                .map_err(|e| OutputError::Io(format!("colour conversion: {e}")))?;
            let y = (oy + i64::from(j)) as usize;
            let x = (ox + i64::from(i0)) as usize;
            let start = (y * stride as usize + x) * 3;
            for (dst, v) in raster[start..start + cols * 3].iter_mut().zip(&flat_out) {
                *dst = quantise(*v);
            }
        }
        Ok(())
    }

    /// Draw `text` centred in a `width` by `strip_h` caption strip and write
    /// it into `out` (the strip's rows of the slot raster). A glyph the font
    /// lacks draws as the font's `.notdef`.
    fn render_caption(
        &self,
        out: &mut [u8],
        width: u32,
        strip_h: u32,
        text: &str,
    ) -> Result<(), OutputError> {
        let n = width as usize * strip_h as usize;
        let permit = self.permit;
        let _scratch =
            permit.lease(MemoryKind::CpuScratch, caption_render_bytes(width, strip_h))?;
        let bg = self.background_linear;
        let mut pixels: Vec<[f32; 4]> = Vec::with_capacity(n);
        pixels.resize(n, [bg[0], bg[1], bg[2], 1.0]);
        let mut image = LinearImage::from_linear_rgba(width, strip_h, pixels)
            .map_err(|e| OutputError::Io(format!("caption strip: {e}")))?;
        let bright = u32::from(self.background[0]) * 3
            + u32::from(self.background[1]) * 6
            + u32::from(self.background[2]);
        let fill = if bright > 1275 {
            0xFF00_0000
        } else {
            0xFFFF_FFFF
        };
        let size = (CAPTION_TEXT_SHARE * strip_h as f32 * 360.0 / width.max(strip_h) as f32)
            .clamp(TextBox::SIZE_BOUNDS.min, TextBox::SIZE_BOUNDS.max);
        let caption: String = text.chars().take(CAPTION_MAX_CHARS).collect();
        let boxed = TextBox::new(&caption, "Liberation Sans")
            .and_then(|b| b.with_size(size))
            .and_then(|b| b.with_position(0.5, 0.5))
            .and_then(|b| b.with_fill(fill))
            .and_then(|b| b.with_outline_width(0.0))
            .map_err(|e| OutputError::LayoutBounds(format!("caption: {e}")))?;
        fotella_edit::text::render_text_float_governed_bundled(
            &mut image,
            &boxed,
            permit.governor(),
        )?;
        let mut flat_in = vec![0.0f32; width as usize * 3];
        let mut flat_out = vec![0.0f32; width as usize * 3];
        for (row, pixels) in out
            .chunks_exact_mut(width as usize * 3)
            .zip(image.pixels().chunks_exact(width as usize))
        {
            for (k, p) in pixels.iter().enumerate() {
                flat_in[k * 3..k * 3 + 3].copy_from_slice(&p[..3]);
            }
            self.to_output
                .convert_flat(&flat_in, &mut flat_out)
                .map_err(|e| OutputError::Io(format!("colour conversion: {e}")))?;
            for (dst, v) in row.iter_mut().zip(&flat_out) {
                *dst = quantise(*v);
            }
        }
        Ok(())
    }

    /// Finish the job: drop every raster, then recompute each used source's
    /// content hash through the uncached reader and compare it with the
    /// captured one (contract section 5). A mismatch is
    /// [`OutputError::SourceChanged`] and the caller must publish nothing.
    pub fn finish(mut self, cancel: &CancelToken) -> Result<ComposeSummary, OutputError> {
        self.cache.clear();
        for &i in &self.used {
            check_cancel(cancel)?;
            let src = &self.sources.0[i];
            let (_lease, mut scratch) = leased_vec(
                self.permit,
                MemoryKind::CpuScratch,
                PUBLISH_SCRATCH_BYTES as usize,
            )?;
            scratch.resize(PUBLISH_SCRATCH_BYTES as usize, 0);
            let io = |e: std::io::Error| match e.kind() {
                std::io::ErrorKind::NotFound => changed(src),
                _ => OutputError::Io(format!("{}: {e}", src.path.display())),
            };
            let mut reader = UncachedReader::open(&src.path, scratch).map_err(io)?;
            let (len, hash) = reader.len_and_blake3().map_err(io)?;
            if len != src.stat.len || hash != src.content_hash {
                return Err(changed(src));
            }
        }
        Ok(ComposeSummary {
            peak_leased_bytes: self.peak_leased_bytes(),
            stats: self.stats,
        })
    }
}

/// Compose one band by itself (random access). It renders every slot the band
/// crosses and drops them on return, so a caller that walks a page this way
/// pays for each slot again. [`BandComposer`] is the sequential route and
/// the only one that rechecks content hashes ([`BandComposer::finish`]).
///
/// The contract listed RGBA8 and no governor; this returns RGB8 under the
/// permit (amendment recorded by the conductor).
pub fn compose_band(
    doc: &LayoutDocument,
    sources: &OutputSources,
    permit: &AdmissionPermit,
    page_index: usize,
    band_index: u32,
    cancel: &CancelToken,
) -> Result<LeasedBand, OutputError> {
    let mut composer = BandComposer::new(doc, sources, permit)?;
    if page_index >= doc.pages.len() {
        return Err(OutputError::LayoutBounds(format!(
            "page {page_index} of {}",
            doc.pages.len()
        )));
    }
    composer.render_band(page_index, band_index, cancel)
}

// --------------------------------------------------------------- resampling

/// Source taps for destination index `i` when `src` samples become `dst`:
/// overlap fractions of the box `[i * s, (i + 1) * s)` when shrinking, two
/// bilinear taps (centres aligned) when enlarging. Weights sum to one.
fn taps(src: u32, dst: u32, i: u32, out: &mut Vec<(u32, f32)>) {
    let s = f64::from(src) / f64::from(dst);
    if s > 1.0 {
        let a = f64::from(i) * s;
        let b = a + s;
        let first = a.floor() as u32;
        let last = (b.ceil() as u32).min(src);
        for k in first..last {
            let lo = a.max(f64::from(k));
            let hi = b.min(f64::from(k) + 1.0);
            let w = ((hi - lo) / s) as f32;
            if w > 0.0 {
                out.push((k, w));
            }
        }
    } else {
        let c = (f64::from(i) + 0.5) * s - 0.5;
        let f = c.floor();
        let t = (c - f) as f32;
        let last = i64::from(src) - 1;
        let k0 = (f as i64).clamp(0, last) as u32;
        let k1 = (f as i64 + 1).clamp(0, last) as u32;
        if k0 == k1 {
            out.push((k0, 1.0));
        } else {
            if t < 1.0 {
                out.push((k0, 1.0 - t));
            }
            if t > 0.0 {
                out.push((k1, t));
            }
        }
    }
}

/// Reads rows of a frame after `turns` clockwise quarter turns.
struct RowSource<'f> {
    frame: &'f Frame,
    turns: u8,
    width: usize,
    height: usize,
    /// A tiled frame's row buffer.
    row: Vec<[f32; 4]>,
    /// A tiled frame's cached columns, column-major, for odd turns.
    strip: Vec<[f32; 4]>,
    strip_first: usize,
    strip_cols: usize,
    strip_cap: usize,
}

impl<'f> RowSource<'f> {
    fn new(frame: &'f Frame, turns: u8) -> Self {
        let (w, h) = frame.dims();
        let (width, height) = (w as usize, h as usize);
        let tiled = matches!(frame, Frame::Tiled(_));
        let strip_cap = ((RESAMPLE_STRIP_BYTES / (height as u64 * 16)).max(1)) as usize;
        Self {
            frame,
            turns,
            width,
            height,
            row: if tiled {
                vec![[0.0; 4]; width]
            } else {
                Vec::new()
            },
            strip: if tiled && turns % 2 == 1 {
                vec![[0.0; 4]; strip_cap.min(width) * height]
            } else {
                Vec::new()
            },
            strip_first: 0,
            strip_cols: 0,
            strip_cap: strip_cap.min(width),
        }
    }

    fn tiled_read(&mut self, y: usize) -> Result<(), OutputError> {
        let Frame::Tiled(t) = self.frame else {
            return Ok(());
        };
        t.read_row(y as u32, &mut self.row)
            .map_err(|e| tiled_error(Path::new(""), e))
    }

    /// Fill `out[..rotated width]` with rotated row `ry`.
    fn fill(&mut self, ry: u32, out: &mut [[f32; 4]]) -> Result<(), OutputError> {
        let ry = ry as usize;
        let (w, h) = (self.width, self.height);
        match self.frame {
            Frame::Image(image) => {
                let pix = image.image().pixels();
                match self.turns {
                    0 => out[..w].copy_from_slice(&pix[ry * w..(ry + 1) * w]),
                    2 => {
                        let src = &pix[(h - 1 - ry) * w..(h - ry) * w];
                        for (o, p) in out[..w].iter_mut().zip(src.iter().rev()) {
                            *o = *p;
                        }
                    }
                    1 => {
                        for (rx, o) in out[..h].iter_mut().enumerate() {
                            *o = pix[(h - 1 - rx) * w + ry];
                        }
                    }
                    _ => {
                        for (rx, o) in out[..h].iter_mut().enumerate() {
                            *o = pix[rx * w + (w - 1 - ry)];
                        }
                    }
                }
                Ok(())
            }
            Frame::Tiled(_) => match self.turns {
                0 => {
                    self.tiled_read(ry)?;
                    out[..w].copy_from_slice(&self.row[..w]);
                    Ok(())
                }
                2 => {
                    self.tiled_read(h - 1 - ry)?;
                    for (o, p) in out[..w].iter_mut().zip(self.row[..w].iter().rev()) {
                        *o = *p;
                    }
                    Ok(())
                }
                turns => {
                    let x = if turns == 1 { ry } else { w - 1 - ry };
                    if x < self.strip_first || x >= self.strip_first + self.strip_cols {
                        self.refill_strip(x, turns == 1)?;
                    }
                    let column =
                        &self.strip[(x - self.strip_first) * h..(x - self.strip_first + 1) * h];
                    for (rx, o) in out[..h].iter_mut().enumerate() {
                        *o = if turns == 1 {
                            column[h - 1 - rx]
                        } else {
                            column[rx]
                        };
                    }
                    Ok(())
                }
            },
        }
    }

    /// Cache the columns around `x`, ahead of the direction of travel.
    fn refill_strip(&mut self, x: usize, ascending: bool) -> Result<(), OutputError> {
        let (w, h) = (self.width, self.height);
        let cols = self.strip_cap.min(w);
        let first = if ascending {
            x.min(w - cols)
        } else {
            (x + 1).saturating_sub(cols)
        };
        for y in 0..h {
            self.tiled_read(y)?;
            for c in 0..cols {
                self.strip[c * h + y] = self.row[first + c];
            }
        }
        self.strip_first = first;
        self.strip_cols = cols;
        Ok(())
    }
}

// ------------------------------------------------------------ raster route

fn export_error(e: ExportError) -> OutputError {
    match e {
        ExportError::DestinationExists { path } => OutputError::DestinationExists(path),
        ExportError::Memory { source, .. } => OutputError::Memory(source),
        ExportError::Cancelled => OutputError::Cancelled,
        other => OutputError::Io(other.to_string()),
    }
}

/// Write a single-page document as a PNG or JPEG file.
///
/// The composer fills a spilled [`TiledImage`] one band at a time (tile edge
/// [`BAND_ROWS`], so one band is one tile row and `from_fn` asks for the
/// tiles of a row left to right), the content hashes are rechecked, and only
/// then does `export_tiled` write and publish the file. A multi-page
/// document is [`OutputError::LayoutBounds`]. The export writer always
/// embeds sRGB, so a Display P3 document is refused with
/// [`OutputError::LayoutBounds`] rather than written in the wrong space.
///
/// `permit` must reserve at least [`DocumentPlan::raster_route_bytes`].
pub fn write_raster(
    doc: &LayoutDocument,
    sources: &OutputSources,
    permit: &AdmissionPermit,
    dest: &Path,
    format: ExportFormat,
    job_id: OutputJobId,
    cancel: &CancelToken,
) -> Result<OutputReport, OutputError> {
    write_raster_observed(
        doc,
        sources,
        permit,
        dest,
        format,
        job_id,
        cancel,
        &crate::pdf::NoObserver,
    )
}

/// [`write_raster`] that reports each band to `observer`, then
/// [`OutputStage::Publishing`] before `export_tiled`. That call stages,
/// flushes, validates and publishes by itself and takes no cancel token, so
/// this route has no flushing or validating stage, and a cancel after the
/// final hash recheck is not observed.
#[allow(clippy::too_many_arguments)]
pub fn write_raster_observed(
    doc: &LayoutDocument,
    sources: &OutputSources,
    permit: &AdmissionPermit,
    dest: &Path,
    format: ExportFormat,
    job_id: OutputJobId,
    cancel: &CancelToken,
    observer: &dyn OutputObserver,
) -> Result<OutputReport, OutputError> {
    write_raster_observed_with_loader(
        doc,
        sources,
        permit,
        dest,
        format,
        job_id,
        cancel,
        observer,
        &RASTER_SOURCE_LOADER,
    )
}

/// [`write_raster_observed`] through a caller-supplied path loader.
#[allow(clippy::too_many_arguments)]
pub fn write_raster_observed_with_loader(
    doc: &LayoutDocument,
    sources: &OutputSources,
    permit: &AdmissionPermit,
    dest: &Path,
    format: ExportFormat,
    job_id: OutputJobId,
    cancel: &CancelToken,
    observer: &dyn OutputObserver,
    loader: &dyn SourceLoader,
) -> Result<OutputReport, OutputError> {
    if doc.pages.len() != 1 {
        return Err(OutputError::LayoutBounds(format!(
            "a raster file holds one page, not {}",
            doc.pages.len()
        )));
    }
    if doc.profile != OutputProfile::Srgb {
        return Err(OutputError::LayoutBounds(
            "the raster writer embeds sRGB and cannot carry a display_p3 output".into(),
        ));
    }
    check_cancel(cancel)?;
    if dest.exists() {
        return Err(OutputError::DestinationExists(dest.to_path_buf()));
    }
    let plan = plan_for_permit(
        doc,
        sources,
        permit
            .peak_bytes()
            .saturating_sub(fotella_image::tile_bytes(BAND_ROWS)),
        loader,
    )?;
    let needed = plan.raster_route_bytes(format);
    if permit.peak_bytes() < needed {
        return Err(OutputError::Memory(MemoryError::BudgetExceeded {
            requested_bytes: needed,
            active_bytes: 0,
            budget_bytes: permit.peak_bytes(),
        }));
    }
    let (width, height) = page_px(doc.pages[0].width_pt, doc.pages[0].height_pt, doc.dpi);
    let mut composer = BandComposer::new_with_loader(doc, sources, permit, loader)?;
    let to_linear = Transform::to_working(Profile::builtin(BuiltinProfile::Srgb))
        .map_err(|e| OutputError::Io(format!("colour transform: {e}")))?;
    let first_used = composer.used.first().copied().unwrap_or(0);
    let metadata_source = sources.0[first_used].path.clone();

    let total_bands = u64::from(height.div_ceil(BAND_ROWS));
    observer.stage(OutputStage::Rendering(OutputProgress {
        completed_units: 0,
        total_units: total_bands,
    }));

    let mut failure: Option<OutputError> = None;
    let mut current: Option<LeasedBand> = None;
    let row_floats = BAND_ROWS as usize * 3;
    let _scratch = permit.lease(MemoryKind::CpuScratch, row_floats as u64 * 8)?;
    let mut flat_in = vec![0.0f32; row_floats];
    let mut flat_out = vec![0.0f32; row_floats];
    let built = TiledImage::from_fn(
        width,
        height,
        BAND_ROWS,
        1,
        true,
        permit.governor(),
        |tx, ty, interior_w, interior_h, tile| {
            let mut fill = || -> Result<(), OutputError> {
                if tx == 0 {
                    current = None;
                    current = composer.next_band(cancel)?;
                    observer.stage(OutputStage::Rendering(OutputProgress {
                        completed_units: u64::from(ty) + 1,
                        total_units: total_bands,
                    }));
                }
                let band = current
                    .as_ref()
                    .filter(|b| b.band_index == ty)
                    .ok_or_else(|| OutputError::Io("the composer lost its band order".into()))?;
                let x0 = tx as usize * BAND_ROWS as usize;
                for row in 0..interior_h {
                    let from = (row * width as usize + x0) * 3;
                    for (dst, byte) in flat_in[..interior_w * 3]
                        .iter_mut()
                        .zip(&band.rgb()[from..from + interior_w * 3])
                    {
                        *dst = f32::from(*byte) / 255.0;
                    }
                    to_linear
                        .convert_flat(&flat_in[..interior_w * 3], &mut flat_out[..interior_w * 3])
                        .map_err(|e| OutputError::Io(format!("colour conversion: {e}")))?;
                    for c in 0..interior_w {
                        tile[row * BAND_ROWS as usize + c] = [
                            flat_out[c * 3],
                            flat_out[c * 3 + 1],
                            flat_out[c * 3 + 2],
                            1.0,
                        ];
                    }
                }
                Ok(())
            };
            fill().map_err(|e| {
                failure = Some(e);
                TiledImageError::Overflow {
                    context: "output composer stopped",
                }
            })
        },
    );
    let tiled = match built {
        Ok(tiled) => tiled,
        Err(e) => {
            return Err(failure.unwrap_or_else(|| tiled_error(&metadata_source, e)));
        }
    };
    drop(current);
    let summary = composer.finish(cancel)?;
    check_cancel(cancel)?;
    observer.stage(OutputStage::Publishing);
    check_cancel(cancel)?;
    let record = fotella_export::export_tiled(
        &tiled,
        &SourceColour::AssumedSrgb,
        format,
        dest,
        MetadataPolicy::Strip(&metadata_source),
        permit.governor(),
    )
    .map_err(export_error)?;
    drop(tiled);
    let bytes_written = std::fs::metadata(dest)
        .map_err(|e| OutputError::Io(format!("{}: {e}", dest.display())))?
        .len();
    Ok(OutputReport {
        job_id,
        pages_written: 1,
        bytes_written,
        path: Some(PathBuf::from(dest)),
        durability: Some(record.durability),
        spool_receipt: None,
        peak_leased_bytes: summary
            .peak_leased_bytes
            .max(permit.governor().snapshot().peak_bytes),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taps_weights_sum_to_one() {
        let mut v = Vec::new();
        for (src, dst) in [
            (1000, 1125),
            (1125, 1000),
            (4000, 300),
            (7, 7),
            (3, 10),
            (10, 3),
        ] {
            for i in 0..dst {
                v.clear();
                taps(src, dst, i, &mut v);
                let sum: f32 = v.iter().map(|t| t.1).sum();
                assert!((sum - 1.0).abs() < 1e-4, "{src}->{dst} at {i}: {sum}");
                assert!(v.iter().all(|t| t.0 < src));
            }
        }
    }

    /// A permit too small for a slot raster refuses at the lease, before any
    /// pixel exists. The source file is never opened: the file only has to
    /// stat.
    #[test]
    fn slot_raster_lease_is_refused_before_a_pixel_exists_or_a_source_is_read() {
        use crate::layout::{
            layout_template, FitMode, MarginPt, Orientation, PaperSize, PrintTemplate, TemplateSpec,
        };
        let path =
            std::env::temp_dir().join(format!("fotella-print-unit-{}.bin", std::process::id()));
        std::fs::write(&path, b"not an image").unwrap();
        let source = OutputSource {
            path: path.clone(),
            content_hash: [0; 32],
            stat: stat_source(&path).unwrap(),
            file_key: file_key(&path).unwrap(),
            edit_record: Vec::new(),
            metadata: Vec::new(),
            colour: SourceColour::AssumedSrgb,
        };
        let sources = OutputSources(vec![source]);
        let doc = layout_template(&TemplateSpec {
            paper: PaperSize::Letter,
            orientation: Orientation::Portrait,
            margins: MarginPt {
                top: 36.0,
                right: 36.0,
                bottom: 36.0,
                left: 36.0,
            },
            dpi: 100,
            spacing_pt: 0.0,
            background_rgba8: [255; 4],
            profile: OutputProfile::Srgb,
            template: PrintTemplate::Single,
            fit: FitMode::Contain,
            input_count: 1,
        })
        .unwrap();
        let governor = MemoryGovernor::new(1 << 20).unwrap();
        let permit = governor
            .admit(
                AdmissionRequest {
                    peak_bytes: 64 << 10,
                    mode: AdmissionMode::Shared,
                },
                &CancelToken::new(),
            )
            .unwrap();
        let mut composer = BandComposer::new_unchecked(&doc, &sources, &permit).unwrap();
        let err = composer.next_band(&CancelToken::new()).unwrap_err();
        assert_eq!(err.token(), "memory_refused");
        let snapshot = permit.governor().snapshot();
        assert_eq!((snapshot.leases_opened, snapshot.granted_bytes), (0, 0));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn lease_comes_before_the_buffer_and_covers_its_capacity() {
        let governor = MemoryGovernor::new(1 << 20).unwrap();
        let permit = governor
            .admit(
                AdmissionRequest {
                    peak_bytes: 4096,
                    mode: AdmissionMode::Shared,
                },
                &CancelToken::new(),
            )
            .unwrap();
        let refused = leased_vec(&permit, MemoryKind::CpuPixels, 4097);
        assert!(matches!(refused, Err(OutputError::Memory(_))));
        let snapshot = permit.governor().snapshot();
        assert_eq!((snapshot.leases_opened, snapshot.granted_bytes), (0, 0));
        let (lease, buffer) = leased_vec(&permit, MemoryKind::CpuPixels, 4096).unwrap();
        assert!(buffer.capacity() as u64 <= lease.bytes());
    }
}
