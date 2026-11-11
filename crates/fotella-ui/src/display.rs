//! The gallery's managed display state: the platform profile adapter, the
//! tracker that re-resolves the profile when the window changes monitors, the
//! live surface declaration, and the hand-off that encodes the lightbox's
//! pixels for the display before iced receives them.
//!
//! The version 1 renderer hands the lightbox sRGB-encoded RGBA8. With a
//! managed target those bytes are decoded to linear Rec.709 and encoded for
//! the monitor profile; with an sRGB fallback they are encoded for sRGB, which
//! leaves them unchanged. Either way the encoded frame holds a lease from the
//! application's governor for as long as iced holds its bytes.
//!
//! When the hand-off cannot encode a frame (a refused lease or an engine
//! failure) the frame is refused, not shown as the renderer's untransformed
//! bytes: the stage shows the refusal, an effect tile stays blank, and the
//! report names each refused surface. A refused small preview leaves the
//! filmstrip on the photo's grid thumbnail, which the report already lists as
//! not display-managed.
//!
//! Grid thumbnails do not pass through the display transform. They are sRGB
//! bytes, which is what the sRGB fallback shows, and the report says so in its
//! own row, including when a display is managed.

//!
//! The hand-off is the display node of the backend report. Each stage frame
//! it encodes returns an [`ExecutedNode`] naming what encoded it. Under an
//! sRGB fallback that is the CPU, and the node's reason is the fallback
//! reason the transform carries, unchanged, so the row reads exactly as the
//! `Display transform:` row of the display report. The GPU lookup table
//! ([`fotella_gpu::display_lut::ArmedDisplayLut`]) is armed from the live
//! transform each time it changes; it refuses a fallback target, so no
//! monitor-profile table is armed until a retained compositor observation
//! makes the verdict managed. A transform built for a profile without a
//! verdict ([`DisplayTarget::Profile`]) is refused as well.

use std::sync::Arc;

use bytes::Bytes;
use fotella_core::backend::{
    Backend, Determinism, ExecutedNode, GpuMemory, NodeDecl, NodeStage, Precision, Ran, Tiling,
};
use fotella_core::{ComputeBackend, MemoryGovernor, MemoryKind};
use fotella_gpu::display_lut::ArmedDisplayLut;
use fotella_gpu::GpuContext;
use fotella_image::display::{
    DisplayProfileSource, DisplayTarget, DisplayTracker, DisplayTransform, SurfacePassThrough,
    PROFILE_TRANSFORM_IS_NOT_A_DISPLAY,
};
use fotella_image::LinearImage;
use iced::widget::image::Handle;

use crate::loader::Decoded;
use crate::photo_grid::Thumb;
use crate::surface::{SurfaceDeclaration, PLATFORM};

/// What the app supplies for the managed display path.
#[derive(Clone)]
pub struct DisplayConfig {
    /// The application's one memory governor; display frames lease from it.
    pub governor: MemoryGovernor,
    /// The platform's profile adapter. A declaration is checked against
    /// [`crate::surface::COMPOSITOR_OBSERVATIONS`], the retained table, which
    /// is empty; there is no field for injecting another.
    pub source: Arc<dyn DisplayProfileSource>,
    /// The GPU device for the display lookup table, or why there is none.
    pub gpu: Result<Arc<GpuContext>, String>,
}

impl std::fmt::Debug for DisplayConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DisplayConfig")
            .field("source", &self.source.name())
            .field("gpu", &self.gpu.as_ref().map(|g| g.adapter().to_string()))
            .finish()
    }
}

/// What the display transform node declares.
pub fn display_decl() -> NodeDecl {
    NodeDecl {
        name: "Display transform",
        backends: &[Backend::Cpu, Backend::Gpu],
        no_gpu: None,
        precision: Precision::LinearF32,
        tiling: Tiling::Tiles { halo: 0 },
        scratch_bytes_per_pixel: 16,
        fixed_scratch_bytes: 0,
        determinism: Determinism::BitExact,
        gpu_determinism: Some(Determinism::WithinCodes {
            codes: fotella_gpu::display_lut::LUT_TOLERANCE_CODES,
        }),
    }
}

/// The display LUT armed for `transform`, or why not. An sRGB fallback's
/// refusal is the fallback's own reason.
fn arm(
    transform: &DisplayTransform,
    gpu: &Result<Arc<GpuContext>, String>,
    governor: &MemoryGovernor,
) -> Result<Arc<ArmedDisplayLut>, String> {
    match transform.target() {
        DisplayTarget::SrgbFallback { reason } => return Err(reason.clone()),
        DisplayTarget::Profile { .. } => return Err(PROFILE_TRANSFORM_IS_NOT_A_DISPLAY.into()),
        DisplayTarget::Managed { .. } => {}
    }
    let gpu = gpu
        .as_ref()
        .map_err(|e| format!("no GPU for the display LUT: {e}"))?;
    ArmedDisplayLut::arm(transform, gpu, governor).map(Arc::new)
}

/// The surface verdict before the live window has been read.
pub const SURFACE_NOT_YET_READ: &str = "the window's surface declaration has not been read yet";

/// The verdict a live declaration gives against the retained compositor
/// measurements. A declaration of no colour match is not enough by itself:
/// without a retained measurement of the compositor for that surface the path
/// stays a fallback, and the reason says which step is missing.
pub fn verdict(surface: &Result<SurfaceDeclaration, String>) -> SurfacePassThrough {
    match surface {
        Ok(d) if d.passes_bytes_through() => match d.observed() {
            Some(observation) => SurfacePassThrough::Proven {
                observation,
                declaration: d.line(),
            },
            None => SurfacePassThrough::Unproven(format!(
                "the compositor step is unmeasured: the layer declares no colour match ({}), but no \
                 on-screen measurement on {PLATFORM} shows the compositor leaves a {} layer unmatched",
                d.line(),
                d.pixel_format_name()
            )),
        },
        Ok(d) => SurfacePassThrough::Unproven(format!(
            "the surface is colour-matched or not an 8-bit unorm layer ({})",
            d.line()
        )),
        Err(e) => SurfacePassThrough::Unproven(format!("surface declaration unreadable: {e}")),
    }
}

/// The encoder a render thread carries: the transform current when the render
/// started and the governor to lease from.
#[derive(Clone)]
pub struct Handoff {
    governor: MemoryGovernor,
    transform: Arc<DisplayTransform>,
    request: ComputeBackend,
    /// The armed table and its device, or why the table is not used.
    lut: Result<(Arc<ArmedDisplayLut>, Arc<GpuContext>), String>,
}

impl std::fmt::Debug for Handoff {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Handoff")
            .field("transform", &self.transform)
            .field("request", &self.request)
            .field("lut", &self.lut.as_ref().map(|_| "armed"))
            .finish()
    }
}

impl Handoff {
    /// Encode sRGB-encoded RGBA8 for the display and wrap it for iced. On a
    /// refused lease or an engine failure the frame is refused with the
    /// reason; the renderer's bytes are never shown in its place.
    pub fn thumb(&self, d: Decoded) -> Result<Thumb, String> {
        self.thumb_recorded(d).0
    }

    /// [`Self::thumb`], and the display node as it ran.
    pub fn thumb_recorded(&self, d: Decoded) -> (Result<Thumb, String>, ExecutedNode) {
        let mut node =
            ExecutedNode::new(display_decl(), NodeStage::Display, self.request, Ran::Cpu);
        let mut lut_failed = None;
        if let Ok((lut, gpu)) = &self.lut {
            match self.encode_lut(lut, gpu, &d) {
                Ok((thumb, memory)) => {
                    node.ran = Ran::GpuLut;
                    node.gpu = Some(memory);
                    return (Ok(thumb), node);
                }
                Err(e) => {
                    lut_failed = Some(format!("the GPU LUT run failed, so the CPU ran it: {e}"))
                }
            }
        }
        match self.transform.target() {
            DisplayTarget::SrgbFallback { reason } => {
                node.detail = " to sRGB".into();
                node.reason = Some(reason.clone());
            }
            DisplayTarget::Profile { .. } => {
                node.detail = ", to a profile with no display verdict".into();
                node.reason = Some(PROFILE_TRANSFORM_IS_NOT_A_DISPLAY.into());
            }
            DisplayTarget::Managed { .. } => {
                node.detail = ", matrix-shaper".into();
                if self.request != ComputeBackend::Cpu {
                    node.reason = Some(match (lut_failed, &self.lut) {
                        (Some(e), _) => e,
                        (None, Err(why)) => why.clone(),
                        (None, Ok(_)) => "the GPU LUT was not used".into(),
                    });
                }
            }
        }
        let shown = self
            .transform
            .encode_srgb8(&self.governor, d.width, d.height, &d.rgba)
            .map_err(|e| e.to_string())
            .map(|frame| {
                let (width, height) = (frame.width, frame.height);
                Thumb {
                    handle: Handle::from_rgba(width, height, Bytes::from_owner(frame)),
                    width,
                    height,
                }
            });
        (shown, node)
    }

    /// Encode through the armed table: the linear copy is leased for the
    /// call, the encoded frame holds its own lease.
    fn encode_lut(
        &self,
        lut: &ArmedDisplayLut,
        gpu: &GpuContext,
        d: &Decoded,
    ) -> Result<(Thumb, GpuMemory), String> {
        let linear_bytes = u64::from(d.width) * u64::from(d.height) * 16;
        let _linear_lease = self
            .governor
            .try_acquire(MemoryKind::CpuScratch, linear_bytes)
            .map_err(|e| format!("display frame: {e}"))?;
        let linear =
            LinearImage::from_srgb8(d.width, d.height, &d.rgba).map_err(|e| e.to_string())?;
        let frame = lut.encode(gpu, &linear, &self.governor)?;
        let memory = GpuMemory {
            requested_bytes: frame.requested_gpu_bytes,
            padding_estimate_bytes: frame.padding_estimate_bytes,
        };
        let (width, height) = (frame.width, frame.height);
        Ok((
            Thumb {
                handle: Handle::from_rgba(width, height, Bytes::from_owner(frame)),
                width,
                height,
            },
            memory,
        ))
    }
}

/// The fallback reason when the user turns colour management off on a
/// proven surface.
pub const TURNED_OFF: &str = "turned off in View > Use Color Management";

/// Why View > Use Color Management is disabled on a platform with no
/// retained compositor observation.
pub const NOT_VERIFIED_HERE: &str = "Colour management is not verified on this platform in 1.0.";

/// Why View > Use Color Management is disabled on a platform that has an
/// observation, for a window whose surface it does not cover.
pub const WINDOW_NOT_PROVEN: &str =
    "This window's surface is not covered by a compositor observation. Settings > Display says why.";

/// The gallery's live display state.
#[derive(Debug)]
pub struct DisplayRuntime {
    config: DisplayConfig,
    tracker: DisplayTracker,
    surface: Option<Result<SurfaceDeclaration, String>>,
    /// The live surface's own verdict, before the user's switch applies.
    live: SurfacePassThrough,
    /// View > Use Color Management. On by default.
    color_management: bool,
    /// The frames the last lightbox render refused, by surface and reason:
    /// `stage: ...`, `small preview: ...`, `effect tile 3: ...`.
    pub refused: Vec<String>,
    /// The settings' backend request.
    request: ComputeBackend,
    /// The GPU table armed for the current transform, or why not.
    lut: Result<Arc<ArmedDisplayLut>, String>,
}

impl DisplayRuntime {
    /// Start on the main display, with the surface not yet read, which is an
    /// sRGB fallback until the live window says otherwise.
    pub fn new(config: DisplayConfig) -> Self {
        let live = SurfacePassThrough::Unproven(SURFACE_NOT_YET_READ.into());
        let tracker = DisplayTracker::new(config.source.as_ref(), live.clone());
        let lut = arm(tracker.transform(), &config.gpu, &config.governor);
        Self {
            config,
            tracker,
            surface: None,
            live,
            color_management: true,
            refused: Vec::new(),
            request: ComputeBackend::Cpu,
            lut,
        }
    }

    /// The application's memory governor, which display frames and the
    /// lightbox's version 2 preview lease from.
    pub fn governor(&self) -> &MemoryGovernor {
        &self.config.governor
    }

    /// The application's GPU device, or why there is none.
    pub fn gpu(&self) -> &Result<Arc<GpuContext>, String> {
        &self.config.gpu
    }

    /// The backend the settings request, for the next render's display node.
    pub fn set_request(&mut self, request: ComputeBackend) {
        self.request = request;
    }

    /// Re-arm the GPU table from the transform now current.
    fn rearm(&mut self) {
        self.lut = arm(
            self.tracker.transform(),
            &self.config.gpu,
            &self.config.governor,
        );
    }

    /// The GPU table armed for the current transform, or why not: under an
    /// sRGB fallback, the fallback's reason.
    pub fn lut(&self) -> Result<&ArmedDisplayLut, &str> {
        self.lut.as_deref().map_err(String::as_str)
    }

    /// The verdict the tracker resolves with: the live one, unless the user
    /// turned colour management off on a proven surface.
    fn effective(&self) -> SurfacePassThrough {
        match (&self.live, self.color_management) {
            (SurfacePassThrough::Proven { .. }, false) => {
                SurfacePassThrough::Unproven(TURNED_OFF.into())
            }
            (live, _) => live.clone(),
        }
    }

    /// Whether View > Use Color Management can change anything: the live
    /// surface is proven by a retained compositor observation.
    pub fn color_management_available(&self) -> bool {
        matches!(self.live, SurfacePassThrough::Proven { .. })
    }

    /// Why View > Use Color Management is disabled, or `None` when it is
    /// enabled. The Display rows in Settings carry the full reason.
    pub fn color_management_disabled_reason(&self) -> Option<&'static str> {
        if self.color_management_available() {
            return None;
        }
        let observed_here = fotella_image::display::COMPOSITOR_OBSERVATIONS
            .iter()
            .any(|o| o.key().platform == PLATFORM);
        Some(if observed_here {
            WINDOW_NOT_PROVEN
        } else {
            NOT_VERIFIED_HERE
        })
    }

    /// The user's View > Use Color Management choice. True when the
    /// transform changed.
    pub fn set_color_management(&mut self, on: bool) -> bool {
        self.color_management = on;
        let changed = self
            .tracker
            .set_surface(self.config.source.as_ref(), self.effective());
        if changed {
            self.rearm();
        }
        changed
    }

    /// The user's View > Use Color Management choice.
    pub fn color_management(&self) -> bool {
        self.color_management
    }

    /// The live window's declaration arrived. True when the transform changed.
    pub fn set_surface(&mut self, surface: Result<SurfaceDeclaration, String>) -> bool {
        self.live = verdict(&surface);
        let on = surface.as_ref().ok().and_then(|d| d.display);
        self.surface = Some(surface);
        let mut changed = self
            .tracker
            .set_surface(self.config.source.as_ref(), self.effective());
        // The window's own screen, which may not be the main display.
        if let Some(id) = on {
            changed |= self.tracker.set_display(
                self.config.source.as_ref(),
                fotella_image::display::DisplayId(id),
            );
        }
        if changed {
            self.rearm();
        }
        changed
    }

    /// The window moved; its centre is at `(x, y)` in global points. True
    /// when it is on another display and the transform changed.
    pub fn window_moved(&mut self, x: f64, y: f64) -> bool {
        let changed = self.tracker.window_moved(self.config.source.as_ref(), x, y);
        if changed {
            self.rearm();
        }
        changed
    }

    /// The encoder for the next render: the current transform, and the
    /// armed table when the request allows a GPU and one is armed.
    pub fn handoff(&self) -> Handoff {
        let lut = match (&self.lut, self.request, &self.config.gpu) {
            (_, ComputeBackend::Cpu, _) => Err("the CPU was requested".into()),
            (Ok(lut), _, Ok(gpu)) => Ok((lut.clone(), gpu.clone())),
            (Err(why), _, _) => Err(why.clone()),
            (Ok(_), _, Err(e)) => Err(format!("no GPU for the display LUT: {e}")),
        };
        Handoff {
            governor: self.config.governor.clone(),
            transform: self.tracker.transform().clone(),
            request: self.request,
            lut,
        }
    }

    /// How many times the profile was resolved.
    pub fn resolutions(&self) -> u32 {
        self.tracker.resolutions()
    }

    /// The display the window is tracked on, when known. It follows the
    /// window under an sRGB fallback too.
    pub fn display(&self) -> Option<fotella_image::display::DisplayId> {
        self.tracker.display()
    }

    /// Display-ICC and display-bounds capability lines for the display the
    /// window is tracked on, read through the same profile source the
    /// transform uses. With no tracked display, a platform whose adapter is
    /// missing still reports its `Unsupported` reason; otherwise each line is
    /// a typed `Failed` carrying why, never an empty list.
    /// [claude-code 2026-10-31]
    pub fn capability_lines(&self) -> Vec<String> {
        let source = self.config.source.as_ref();
        let display = self.display().ok_or_else(|| match source.main_display() {
            Ok(d) => format!(
                "the window is not tracked on a display (main display {})",
                d.0
            ),
            Err(e) => format!("the window is not tracked on a display: {e}"),
        });
        let (icc, bounds) = display_capabilities(source, display);
        vec![icc.ci_line(), bounds.ci_line()]
    }

    /// The live surface declaration, when read.
    pub fn surface(&self) -> Option<&Result<SurfaceDeclaration, String>> {
        self.surface.as_ref()
    }

    /// The current transform.
    pub fn transform(&self) -> &Arc<DisplayTransform> {
        self.tracker.transform()
    }

    /// The backend report rows: the display, the transform, the surface, the
    /// grid thumbnails, the transform's memory, and the profile's transfer and
    /// gamut when managed.
    pub fn rows(&self) -> Vec<String> {
        let t = self.tracker.transform();
        let report = t.report();
        let managed = matches!(t.target(), DisplayTarget::Managed { .. });
        let mut rows = vec![report.display];
        rows.push(if self.refused.is_empty() {
            report.transform
        } else {
            format!(
                "{} (last render refused {} frame{}, not shown: {})",
                report.transform,
                self.refused.len(),
                if self.refused.len() == 1 { "" } else { "s" },
                self.refused.join("; ")
            )
        });
        rows.push(match &self.surface {
            Some(Ok(d)) => d.line(),
            Some(Err(e)) => format!("Surface: unreadable ({e})"),
            None => format!("Surface: {SURFACE_NOT_YET_READ}"),
        });
        rows.push(if managed {
            "Grid thumbnails: unmanaged (sRGB bytes shown as this display's device RGB; they do not pass \
             through the display transform)"
                .into()
        } else {
            "Grid thumbnails: sRGB bytes, the same as the sRGB fallback (they do not pass through the display \
             transform)"
                .into()
        });
        let memory = self.config.governor.report([t.table_estimate()]);
        let tables: u64 = memory.estimated.iter().map(|e| e.bytes).sum();
        rows.push(format!(
            "Display memory: colour transform tables {tables} bytes estimated, not leased; display frames \
             lease from the governor, {} bytes active across all its leases",
            memory.exact.active_bytes
        ));
        if managed {
            rows.push(format!("Profile: {}", t.profile().character()));
        }
        rows
    }
}

/// The display-ICC and display-bounds capabilities for `display`, or for no
/// display with the reason there is none. The profile is read through
/// `source` (the same `DisplayProfileSource` the transform uses) and the
/// bounds through [`crate::surface::display_bounds`], the windowing layer's
/// live read. With no display, a source whose platform adapter is missing
/// still reports its `Unsupported` reason, as do bounds on a platform whose
/// monitor API is not wired; anything else is a typed `Failed` carrying the
/// reason. The app's capability aggregation and the window's lines both call
/// this, so the two never disagree. [claude-code 2026-10-31]
pub fn display_capabilities(
    source: &dyn fotella_image::display::DisplayProfileSource,
    display: Result<fotella_image::display::DisplayId, String>,
) -> (
    fotella_core::platform_capability::CapabilityReport<
        fotella_core::platform_capability::DisplayIcc,
    >,
    fotella_core::platform_capability::CapabilityReport<
        fotella_core::platform_capability::DisplayBounds,
    >,
) {
    use fotella_core::platform_capability::{CapabilityReport, UnavailableReason};
    use fotella_image::display::{probe_display_icc, DisplayId};
    match display {
        Ok(display) => (
            probe_display_icc(source, display),
            crate::surface::display_bounds(display),
        ),
        Err(why) => {
            let icc = if source.adapter_missing().is_some() {
                // Answers Unsupported before it reads any display.
                probe_display_icc(source, DisplayId(0))
            } else {
                CapabilityReport::unavailable(
                    fotella_core::Capability::DisplayIcc,
                    UnavailableReason::Failed,
                    why.clone(),
                )
            };
            let bounds = if cfg!(target_os = "macos") {
                CapabilityReport::unavailable(
                    fotella_core::Capability::DisplayBounds,
                    UnavailableReason::Failed,
                    why,
                )
            } else {
                // Answers Unsupported, naming the monitor API not wired here.
                crate::surface::display_bounds(DisplayId(0))
            };
            (icc, bounds)
        }
    }
}

/// The rows when the app configured no display path.
pub fn unconfigured_rows() -> Vec<String> {
    vec![
        "Display: sRGB fallback (no display adapter configured for this run)".into(),
        "Display transform: none (the version 1 sRGB bytes are shown as rendered)".into(),
    ]
}
