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
//! recorded on-screen measurement ([`CompositorObservation`]) shows the
//! compositor leaves that kind of surface unmatched on this platform. The
//! shipped table, [`COMPOSITOR_OBSERVATIONS`], is empty: no such measurement
//! has been made, so every platform reports an sRGB fallback naming the
//! missing step. See `fotella_image::display`.

pub use fotella_image::display::PLATFORM;

/// A recorded on-screen measurement of the compositor for one kind of
/// surface: a capture or instrument reading on a display whose profile
/// differs from sRGB, showing patches encoded for the monitor arrive at the
/// predicted values and not matched a second time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompositorObservation {
    /// The platform measured, as [`PLATFORM`] names it.
    pub platform: &'static str,
    /// The layer's `MTLPixelFormat` value measured.
    pub pixel_format: u64,
    /// Where the measurement is recorded, for the report.
    pub record: &'static str,
}

/// The compositor measurements this build ships with. Empty: the wide-gamut
/// capture that would close the compositor step has not been made. Add an
/// entry only with the record of a passing measurement.
pub const COMPOSITOR_OBSERVATIONS: &[CompositorObservation] = &[];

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

    /// The recorded measurement that covers this surface, when one does:
    /// same platform, same pixel format, and a declaration that passes bytes
    /// through.
    pub fn observed_by<'a>(&self, observations: &'a [CompositorObservation]) -> Option<&'a CompositorObservation> {
        if !self.passes_bytes_through() {
            return None;
        }
        observations
            .iter()
            .find(|o| o.platform == PLATFORM && o.pixel_format == self.pixel_format)
    }

    /// One line for the backend report and the edit-script output.
    pub fn line(&self) -> String {
        format!(
            "Surface: {} {}, layer colorspace {}, EDR {}, window colorspace {}, display {}",
            self.layer_class,
            self.pixel_format_name(),
            self.colorspace.as_deref().unwrap_or("nil (not colour-matched)"),
            if self.extended_dynamic_range { "on" } else { "off" },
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
        Err(format!("the surface declaration probe is not implemented on {PLATFORM}"))
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::SurfaceDeclaration;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2::msg_send;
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
    fn metal_layer<'a>(layer: &'a AnyObject, metal: &AnyClass, depth: u32) -> Option<&'a AnyObject> {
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
            let view = appkit.ns_view.as_ptr().cast::<AnyObject>().as_ref().ok_or("null NSView")?;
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
                    let string_class = AnyClass::get(c"NSString").ok_or("NSString class not found")?;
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
        assert!(!declared(None, 115, true).passes_bytes_through(), "EDR float");
        assert!(declared(None, 80, false).passes_bytes_through(), "iced's web-colors swapchain");
        assert!(!declared(None, 94, false).passes_bytes_through(), "10-bit, unproven");
        assert_eq!(declared(None, 81, false).pixel_format_name(), "BGRA8Unorm_sRGB");
    }

    /// The shipped table holds no measurement, so no declaration is covered;
    /// a measurement covers only its own platform and pixel format, and never
    /// a surface that declares a colour match.
    #[test]
    fn only_a_recorded_measurement_covers_a_declaration() {
        assert!(COMPOSITOR_OBSERVATIONS.is_empty());
        assert!(declared(None, 80, false).observed_by(COMPOSITOR_OBSERVATIONS).is_none());
        let measured = [CompositorObservation {
            platform: PLATFORM,
            pixel_format: 80,
            record: "test record",
        }];
        assert!(declared(None, 80, false).observed_by(&measured).is_some());
        assert!(declared(None, 81, false).observed_by(&measured).is_none(), "other format");
        assert!(declared(Some("kCGColorSpaceSRGB"), 80, false).observed_by(&measured).is_none());
        let elsewhere = [CompositorObservation {
            platform: "another platform",
            ..measured[0].clone()
        }];
        assert!(declared(None, 80, false).observed_by(&elsewhere).is_none());
    }
}
