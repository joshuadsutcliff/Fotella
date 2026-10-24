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

use std::sync::Arc;

use bytes::Bytes;
use fotella_core::MemoryGovernor;
use fotella_image::display::{
    DisplayProfileSource, DisplayTarget, DisplayTracker, DisplayTransform, SurfacePassThrough,
};
use iced::widget::image::Handle;

use crate::loader::Decoded;
use crate::photo_grid::Thumb;
use crate::surface::{CompositorObservation, SurfaceDeclaration, PLATFORM};

/// What the app supplies for the managed display path.
#[derive(Clone)]
pub struct DisplayConfig {
    /// The application's one memory governor; display frames lease from it.
    pub governor: MemoryGovernor,
    /// The platform's profile adapter.
    pub source: Arc<dyn DisplayProfileSource>,
    /// The recorded compositor measurements a declaration must match before
    /// the path is managed. The app passes
    /// [`crate::surface::COMPOSITOR_OBSERVATIONS`], which is empty.
    pub compositor: Vec<CompositorObservation>,
}

impl std::fmt::Debug for DisplayConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DisplayConfig")
            .field("source", &self.source.name())
            .field("compositor", &self.compositor)
            .finish()
    }
}

/// The surface verdict before the live window has been read.
pub const SURFACE_NOT_YET_READ: &str = "the window's surface declaration has not been read yet";

/// The verdict a live declaration gives against the recorded compositor
/// measurements. A declaration of no colour match is not enough by itself:
/// without a measurement of the compositor for that surface the path stays a
/// fallback, and the reason says which step is missing.
pub fn verdict(
    surface: &Result<SurfaceDeclaration, String>,
    compositor: &[CompositorObservation],
) -> SurfacePassThrough {
    match surface {
        Ok(d) if d.passes_bytes_through() => match d.observed_by(compositor) {
            Some(o) => SurfacePassThrough::Proven(format!("{}; compositor measured: {}", d.line(), o.record)),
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
#[derive(Clone, Debug)]
pub struct Handoff {
    governor: MemoryGovernor,
    transform: Arc<DisplayTransform>,
}

impl Handoff {
    /// Encode sRGB-encoded RGBA8 for the display and wrap it for iced. On a
    /// refused lease or an engine failure the frame is refused with the
    /// reason; the renderer's bytes are never shown in its place.
    pub fn thumb(&self, d: Decoded) -> Result<Thumb, String> {
        let frame = self
            .transform
            .encode_srgb8(&self.governor, d.width, d.height, &d.rgba)
            .map_err(|e| e.to_string())?;
        let (width, height) = (frame.width, frame.height);
        Ok(Thumb {
            handle: Handle::from_rgba(width, height, Bytes::from_owner(frame)),
            width,
            height,
        })
    }
}

/// The gallery's live display state.
#[derive(Debug)]
pub struct DisplayRuntime {
    config: DisplayConfig,
    tracker: DisplayTracker,
    surface: Option<Result<SurfaceDeclaration, String>>,
    /// The frames the last lightbox render refused, by surface and reason:
    /// `stage: ...`, `small preview: ...`, `effect tile 3: ...`.
    pub refused: Vec<String>,
}

impl DisplayRuntime {
    /// Start on the main display, with the surface not yet read, which is an
    /// sRGB fallback until the live window says otherwise.
    pub fn new(config: DisplayConfig) -> Self {
        let tracker = DisplayTracker::new(
            config.source.as_ref(),
            SurfacePassThrough::Unproven(SURFACE_NOT_YET_READ.into()),
        );
        Self {
            config,
            tracker,
            surface: None,
            refused: Vec::new(),
        }
    }

    /// The live window's declaration arrived. True when the transform changed.
    pub fn set_surface(&mut self, surface: Result<SurfaceDeclaration, String>) -> bool {
        let v = verdict(&surface, &self.config.compositor);
        let on = surface.as_ref().ok().and_then(|d| d.display);
        self.surface = Some(surface);
        let mut changed = self.tracker.set_surface(self.config.source.as_ref(), v);
        // The window's own screen, which may not be the main display.
        if let Some(id) = on {
            changed |= self
                .tracker
                .set_display(self.config.source.as_ref(), fotella_image::display::DisplayId(id));
        }
        changed
    }

    /// The window moved; its centre is at `(x, y)` in global points. True
    /// when it is on another display and the transform changed.
    pub fn window_moved(&mut self, x: f64, y: f64) -> bool {
        self.tracker.window_moved(self.config.source.as_ref(), x, y)
    }

    /// The encoder for the next render.
    pub fn handoff(&self) -> Handoff {
        Handoff {
            governor: self.config.governor.clone(),
            transform: self.tracker.transform().clone(),
        }
    }

    /// How many times the profile was resolved.
    pub fn resolutions(&self) -> u32 {
        self.tracker.resolutions()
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

/// The rows when the app configured no display path.
pub fn unconfigured_rows() -> Vec<String> {
    vec![
        "Display: sRGB fallback (no display adapter configured for this run)".into(),
        "Display transform: none (the version 1 sRGB bytes are shown as rendered)".into(),
    ]
}
