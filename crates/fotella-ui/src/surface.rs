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
        macos::probe(window)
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
    #[cfg(target_os = "macos")]
    {
        macos::displays()
    }
    #[cfg(not(target_os = "macos"))]
    {
        Vec::new()
    }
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
        macos::display_bounds(display)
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

#[cfg(target_os = "macos")]
mod macos {
    use super::SurfaceDeclaration;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGRect {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGMainDisplayID() -> u32;
        fn CGGetActiveDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
        fn CGDisplayBounds(display: u32) -> CGRect;
        fn CGDisplayCopyDisplayMode(display: u32) -> *const std::ffi::c_void;
        fn CGDisplayModeGetWidth(mode: *const std::ffi::c_void) -> usize;
        fn CGDisplayModeGetPixelWidth(mode: *const std::ffi::c_void) -> usize;
        fn CGDisplayModeRelease(mode: *const std::ffi::c_void);
    }

    /// Live bounds for an active display. `CGDisplayPixelsWide` is not used
    /// for the scale: under a HiDPI mode it returns the mode's point width, so
    /// a Retina panel would read 1x. The mode's pixel width over its point
    /// width is the backing scale. A display that is not active, or a mode
    /// that cannot be read, is a typed `Failed` naming the call.
    /// [claude-code 2026-10-31]
    pub(super) fn display_bounds(
        display: fotella_image::display::DisplayId,
    ) -> fotella_core::platform_capability::CapabilityReport<
        fotella_core::platform_capability::DisplayBounds,
    > {
        use fotella_core::platform_capability::{CapabilityReport, UnavailableReason};
        let failed = |detail: String| {
            CapabilityReport::unavailable(
                fotella_core::Capability::DisplayBounds,
                UnavailableReason::Failed,
                detail,
            )
        };
        let mut ids = [0u32; 16];
        let mut count = 0;
        // SAFETY: the array and count are valid output buffers for CoreGraphics.
        let error =
            unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) };
        if error != 0 {
            return failed(format!("CGGetActiveDisplayList returned CGError {error}"));
        }
        let active = &ids[..(count as usize).min(ids.len())];
        if !active.contains(&display.0) {
            return failed(format!(
                "display {} is not among the {} active displays {active:?}",
                display.0,
                active.len()
            ));
        }
        // SAFETY: the identifier is an active display; CopyDisplayMode returns
        // an owned mode or null, released below exactly once.
        let (r, points, pixels) = unsafe {
            let r = CGDisplayBounds(display.0);
            let mode = CGDisplayCopyDisplayMode(display.0);
            if mode.is_null() {
                return failed(format!(
                    "CGDisplayCopyDisplayMode returned null for display {}",
                    display.0
                ));
            }
            let sizes = (
                CGDisplayModeGetWidth(mode),
                CGDisplayModeGetPixelWidth(mode),
            );
            CGDisplayModeRelease(mode);
            (r, sizes.0, sizes.1)
        };
        if points == 0 {
            return failed(format!(
                "display {} mode reports a zero point width",
                display.0
            ));
        }
        let scale = (pixels as f64 / points as f64 * 1000.0).round() as u32;
        fotella_image::display::display_bounds_report(
            display,
            r.x as i32,
            r.y as i32,
            r.width as u32,
            r.height as u32,
            scale,
        )
    }

    /// Every active display's bounds, in points, main display first.
    pub(super) fn displays() -> Vec<crate::prefs::Display> {
        let mut ids = [0u32; 16];
        let mut count = 0u32;
        // SAFETY: the list has room for `ids.len()` entries and CoreGraphics
        // writes at most that many; the display calls take any display id.
        let (main, bounds) = unsafe {
            if CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) != 0 {
                return Vec::new();
            }
            let main = CGMainDisplayID();
            let ids = &ids[..(count as usize).min(16)];
            (
                main,
                ids.iter()
                    .map(|&id| (id, CGDisplayBounds(id)))
                    .collect::<Vec<_>>(),
            )
        };
        let mut out: Vec<(bool, crate::prefs::Display)> = bounds
            .into_iter()
            .map(|(id, r)| {
                (
                    id != main,
                    crate::prefs::Display {
                        x: r.x as f32,
                        y: r.y as f32,
                        width: r.width as f32,
                        height: r.height as f32,
                    },
                )
            })
            .collect();
        out.sort_by_key(|(other, _)| *other);
        out.into_iter().map(|(_, d)| d).collect()
    }
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject};
    use raw_window_handle::RawWindowHandle;
    use std::ffi::{c_void, CStr};

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGColorSpaceCopyName(space: *const c_void) -> *const c_void;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFStringGetCString(s: *const c_void, buf: *mut u8, size: isize, encoding: u32) -> bool;
        fn CFRelease(object: *const c_void);
    }

    const UTF8: u32 = 0x0800_0100;

    /// The opaque `CGColorSpace` struct, so the Objective-C runtime's type
    /// check sees the `^{CGColorSpace=}` return it declares.
    #[repr(C)]
    struct CGColorSpace {
        _opaque: [u8; 0],
    }

    // SAFETY: the encoding is the one the runtime reports for CGColorSpaceRef.
    unsafe impl objc2::encode::RefEncode for CGColorSpace {
        const ENCODING_REF: objc2::encode::Encoding =
            objc2::encode::Encoding::Pointer(&objc2::encode::Encoding::Struct("CGColorSpace", &[]));
    }

    /// The name of a `CGColorSpaceRef`, or a placeholder for an unnamed one.
    fn colour_space_name(space: *const c_void) -> String {
        // SAFETY: `space` is a live CGColorSpaceRef owned by its caller.
        // CopyName returns an owned CFString or null, released here.
        unsafe {
            let name = CGColorSpaceCopyName(space);
            if name.is_null() {
                return "unnamed (ICC-based)".into();
            }
            let mut buf = [0u8; 256];
            let ok = CFStringGetCString(name, buf.as_mut_ptr(), buf.len() as isize, UTF8);
            CFRelease(name);
            if !ok {
                return "unnamed (ICC-based)".into();
            }
            CStr::from_bytes_until_nul(&buf)
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        }
    }

    fn class_name(obj: &AnyObject) -> String {
        obj.class().name().to_string_lossy().into_owned()
    }

    /// The first `CAMetalLayer` at or below `layer`, two levels deep: wgpu
    /// either sets the view's layer or adds a sublayer to it.
    fn metal_layer<'a>(
        layer: &'a AnyObject,
        metal: &AnyClass,
        depth: u32,
    ) -> Option<&'a AnyObject> {
        // SAFETY: `isKindOfClass:` and `sublayers` are CALayer methods, and
        // `layer` is a live CALayer from the view's layer tree.
        unsafe {
            let is_metal: bool = msg_send![layer, isKindOfClass: metal];
            if is_metal {
                return Some(layer);
            }
            if depth == 0 {
                return None;
            }
            let sublayers: *mut AnyObject = msg_send![layer, sublayers];
            let sublayers = sublayers.as_ref()?;
            let count: usize = msg_send![sublayers, count];
            for i in 0..count {
                let sub: *mut AnyObject = msg_send![sublayers, objectAtIndex: i];
                if let Some(found) = sub.as_ref().and_then(|s| metal_layer(s, metal, depth - 1)) {
                    return Some(found);
                }
            }
            None
        }
    }

    pub(super) fn probe(window: &dyn iced::window::Window) -> Result<SurfaceDeclaration, String> {
        let handle = window.window_handle().map_err(|e| e.to_string())?;
        let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
            return Err("the window is not an AppKit window".into());
        };
        let metal = AnyClass::get(c"CAMetalLayer").ok_or("CAMetalLayer class not found")?;
        // SAFETY: the handle's `ns_view` is a live NSView for the duration of
        // this callback, which iced runs on the main thread. Every message
        // below is a documented NSView, NSWindow, NSScreen, NSColorSpace,
        // NSDictionary, NSNumber or CAMetalLayer accessor, and every pointer
        // is checked for null before use.
        unsafe {
            let view = appkit
                .ns_view
                .as_ptr()
                .cast::<AnyObject>()
                .as_ref()
                .ok_or("null NSView")?;
            let root: *mut AnyObject = msg_send![view, layer];
            let root = root.as_ref().ok_or("the NSView has no layer")?;
            let layer = metal_layer(root, metal, 2)
                .ok_or_else(|| format!("no CAMetalLayer under the view's {}", class_name(root)))?;
            let pixel_format: usize = msg_send![layer, pixelFormat];
            let space: *const CGColorSpace = msg_send![layer, colorspace];
            let colorspace = (!space.is_null()).then(|| colour_space_name(space.cast()));
            let extended_dynamic_range: bool = msg_send![layer, wantsExtendedDynamicRangeContent];

            let ns_window: *mut AnyObject = msg_send![view, window];
            let (mut window_colorspace, mut display) = (None, None);
            if let Some(ns_window) = ns_window.as_ref() {
                let ns_space: *mut AnyObject = msg_send![ns_window, colorSpace];
                if let Some(ns_space) = ns_space.as_ref() {
                    let cg: *const CGColorSpace = msg_send![ns_space, CGColorSpace];
                    if !cg.is_null() {
                        window_colorspace = Some(colour_space_name(cg.cast()));
                    }
                }
                let screen: *mut AnyObject = msg_send![ns_window, screen];
                if let Some(screen) = screen.as_ref() {
                    let desc: *mut AnyObject = msg_send![screen, deviceDescription];
                    let string_class =
                        AnyClass::get(c"NSString").ok_or("NSString class not found")?;
                    let key: *mut AnyObject =
                        msg_send![string_class, stringWithUTF8String: c"NSScreenNumber".as_ptr()];
                    if let (Some(desc), false) = (desc.as_ref(), key.is_null()) {
                        let number: *mut AnyObject = msg_send![desc, objectForKey: key];
                        if let Some(number) = number.as_ref() {
                            let id: u32 = msg_send![number, unsignedIntValue];
                            display = Some(id);
                        }
                    }
                }
            }
            Ok(SurfaceDeclaration {
                layer_class: class_name(layer),
                pixel_format: pixel_format as u64,
                colorspace,
                extended_dynamic_range,
                window_colorspace,
                display,
            })
        }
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
