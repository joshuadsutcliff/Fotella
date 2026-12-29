//! What the window's presentation surface declares to the compositor, read
//! from the live window rather than assumed from the renderer's source.
//!
//! On macOS iced's wgpu renderer presents through a `CAMetalLayer`. This
//! module walks from the window's `NSView` to that layer and reads its pixel
//! format, its `colorspace` (Apple: "The default value is nil, indicating that
//! the rendered content isn't color-matched"), whether it asks for extended
//! dynamic range, the window's own colour space, and the display the window's
//! screen is.
//!
//! A declaration says what the layer asks of the compositor. It does not show
//! what the compositor does. The display path is called managed only when the
//! declaration says the surface's bytes reach the display unmatched and a
//! retained on-screen measurement ([`CompositorObservation`]) shows the
//! compositor leaves that kind of surface unmatched on this platform. The
//! shipped table, [`COMPOSITOR_OBSERVATIONS`], is empty: no such measurement
//! has been made, so every platform reports an sRGB fallback naming the
//! missing step. Observations live in `fotella_image::display`, where they
//! cannot be built outside the table, so no test can inject one.

pub use fotella_image::display::{
    CompositorObservation, ObservationKey, COMPOSITOR_OBSERVATIONS, PLATFORM,
};

/// The surface declaration, as read from the live window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SurfaceDeclaration {
    /// The class of the layer the renderer draws into.
    pub layer_class: String,
    /// The layer's `MTLPixelFormat` value.
    pub pixel_format: u64,
    /// The layer's `colorspace` name, or `None` when it is nil.
    pub colorspace: Option<String>,
    /// The layer's `wantsExtendedDynamicRangeContent`.
    pub extended_dynamic_range: bool,
    /// The colour space of the window's backing store, by name.
    pub window_colorspace: Option<String>,
    /// The `CGDirectDisplayID` of the window's screen.
    pub display: Option<u32>,
}

impl SurfaceDeclaration {
    /// The `MTLPixelFormat` by name, for the values wgpu can choose for an
    /// iced surface.
    pub fn pixel_format_name(&self) -> String {
        match self.pixel_format {
            70 => "RGBA8Unorm".into(),
            71 => "RGBA8Unorm_sRGB".into(),
            80 => "BGRA8Unorm".into(),
            81 => "BGRA8Unorm_sRGB".into(),
            90 => "RGB10A2Unorm".into(),
            94 => "BGR10A2Unorm".into(),
            115 => "RGBA16Float".into(),
            other => format!("MTLPixelFormat {other}"),
        }
    }

    /// Whether the surface hands its bytes to the display unmatched: a nil
    /// layer colour space, no extended range, and an 8-bit unorm format.
    ///
    /// iced 0.14's default `web-colors` feature makes the swapchain
    /// `BGRA8Unorm` and the image atlas `Rgba8Unorm`, so an image's bytes are
    /// sampled and written with no transfer at all. Without that feature both
    /// are the `_sRGB` variants, whose decode on sampling and encode on write
    /// cancel. Either way the layer holds the bytes Fotella handed iced, and
    /// with a nil colour space the compositor shows them as device RGB. A
    /// float or 10-bit layer, EDR, or a declared colour space is not this
    /// case.
    pub fn passes_bytes_through(&self) -> bool {
        self.colorspace.is_none()
            && !self.extended_dynamic_range
            && matches!(self.pixel_format, 70 | 71 | 80 | 81)
    }

    /// The key an observation must carry to cover this surface: this
    /// platform and this pixel format.
    pub fn key(&self) -> ObservationKey {
        ObservationKey {
            platform: PLATFORM,
            pixel_format: self.pixel_format,
        }
    }

    /// Whether an observation with `key` would cover this surface: same
    /// platform, same pixel format, and a declaration that passes bytes
    /// through. A key is not evidence; see [`Self::observed`].
    pub fn covered_by(&self, key: ObservationKey) -> bool {
        self.passes_bytes_through() && key == self.key()
    }

    /// The retained measurement that covers this surface, when the shipped
    /// table holds one.
    pub fn observed(&self) -> Option<&'static CompositorObservation> {
        COMPOSITOR_OBSERVATIONS
            .iter()
            .find(|o| self.covered_by(o.key()))
    }

    /// One line for the backend report and the edit-script output.
    pub fn line(&self) -> String {
        format!(
            "Surface: {} {}, layer colorspace {}, EDR {}, window colorspace {}, display {}",
            self.layer_class,
            self.pixel_format_name(),
            self.colorspace
                .as_deref()
                .unwrap_or("nil (not colour-matched)"),
            if self.extended_dynamic_range {
                "on"
            } else {
                "off"
            },
            self.window_colorspace.as_deref().unwrap_or("unknown"),
            self.display.map_or("unknown".into(), |d| d.to_string()),
        )
    }
}

/// Read the declaration from a live window.
pub fn probe(window: &dyn iced::window::Window) -> Result<SurfaceDeclaration, String> {
    #[cfg(target_os = "macos")]
    {
        let handle = window.window_handle().map_err(|e| e.to_string())?;
        let info = fotella_platform::surface::probe_surface(handle.as_raw())?;
        Ok(SurfaceDeclaration {
            layer_class: info.layer_class,
            pixel_format: info.pixel_format,
            colorspace: info.colorspace,
            extended_dynamic_range: info.extended_dynamic_range,
            window_colorspace: info.window_colorspace,
            display: info.display,
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = window;
        Err(format!(
            "the surface declaration probe is not implemented on {PLATFORM}"
        ))
    }
}

/// The attached displays' bounds, main display first, in the global
/// top-left coordinates a window position uses. Empty where the platform
/// is not read, and the caller then keeps only a saved window's size.
pub fn displays() -> Vec<crate::prefs::Display> {
    fotella_platform::surface::active_displays()
        .into_iter()
        .map(|d| crate::prefs::Display {
            x: d.x,
            y: d.y,
            width: d.width,
            height: d.height,
        })
        .collect()
}

/// The display-bounds capability for a platform display identifier (on macOS
/// a `CGDirectDisplayID`, the id the ColorSync profile source and the window's
/// `NSScreenNumber` use). The windowing layer owns geometry, so the live read
/// is here and reaches the report through
/// `fotella_image::display::display_bounds_report`.
///
/// macOS: `CGDisplayBounds` for the origin and size in points, and the
/// display mode's pixel width over its point width for the backing scale.
/// Elsewhere this UI reads no monitor geometry yet (iced 0.14 exposes no
/// monitor list), so the report is a typed `Unsupported` naming the platform
/// API that is not wired, never a zero-sized or default display.
/// [claude-code 2026-10-31]
pub fn display_bounds(
    display: fotella_image::display::DisplayId,
) -> fotella_core::platform_capability::CapabilityReport<
    fotella_core::platform_capability::DisplayBounds,
> {
    #[cfg(target_os = "macos")]
    {
        use fotella_core::platform_capability::{CapabilityReport, UnavailableReason};
        match fotella_platform::surface::display_mode_bounds(display.0) {
            Ok(b) => fotella_image::display::display_bounds_report(
                display,
                b.x,
                b.y,
                b.width,
                b.height,
                b.scale_milli,
            ),
            Err(detail) => CapabilityReport::unavailable(
                fotella_core::Capability::DisplayBounds,
                UnavailableReason::Failed,
                detail,
            ),
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let api = if cfg!(windows) {
            "EnumDisplayMonitors / GetMonitorInfoW"
        } else if cfg!(target_os = "linux") {
            "XRandR / wl_output"
        } else {
            "a monitor-geometry API"
        };
        fotella_core::platform_capability::CapabilityReport::unavailable(
            fotella_core::Capability::DisplayBounds,
            fotella_core::platform_capability::UnavailableReason::Unsupported,
            format!(
                "{PLATFORM}: display {} bounds need {api}, which fotella-ui does not call yet",
                display.0
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn declared(colorspace: Option<&str>, format: u64, edr: bool) -> SurfaceDeclaration {
        SurfaceDeclaration {
            layer_class: "CAMetalLayer".into(),
            pixel_format: format,
            colorspace: colorspace.map(Into::into),
            extended_dynamic_range: edr,
            window_colorspace: None,
            display: Some(1),
        }
    }

    #[test]
    fn only_an_unmatched_8_bit_srgb_surface_passes_bytes_through() {
        assert!(declared(None, 81, false).passes_bytes_through());
        assert!(
            !declared(Some("kCGColorSpaceSRGB"), 81, false).passes_bytes_through(),
            "a declared space is colour-matched by the compositor"
        );
        assert!(
            !declared(None, 115, true).passes_bytes_through(),
            "EDR float"
        );
        assert!(
            declared(None, 80, false).passes_bytes_through(),
            "iced's web-colors swapchain"
        );
        assert!(
            !declared(None, 94, false).passes_bytes_through(),
            "10-bit, unproven"
        );
        assert_eq!(
            declared(None, 81, false).pixel_format_name(),
            "BGRA8Unorm_sRGB"
        );
    }

    /// The shipped table holds no measurement, so no declaration is covered.
    /// The matching rule is checked on keys, which are not evidence: a key
    /// covers only its own platform and pixel format, and never a surface that
    /// declares a colour match. No observation is built here; none can be.
    #[test]
    fn only_a_recorded_measurement_covers_a_declaration() {
        assert!(COMPOSITOR_OBSERVATIONS.is_empty());
        assert!(declared(None, 80, false).observed().is_none());
        let key = ObservationKey {
            platform: PLATFORM,
            pixel_format: 80,
        };
        assert_eq!(declared(None, 80, false).key(), key);
        assert!(declared(None, 80, false).covered_by(key));
        assert!(!declared(None, 81, false).covered_by(key), "other format");
        assert!(!declared(Some("kCGColorSpaceSRGB"), 80, false).covered_by(key));
        let elsewhere = ObservationKey {
            platform: "another platform",
            ..key
        };
        assert!(!declared(None, 80, false).covered_by(elsewhere));
    }
}
