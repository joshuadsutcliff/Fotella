//! macOS CoreGraphics display geometry and AppKit/CAMetalLayer surface probes.

use raw_window_handle::RawWindowHandle;

/// Raw surface properties inspected from a live AppKit `NSView`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SurfaceInfo {
    pub layer_class: String,
    pub pixel_format: u64,
    pub colorspace: Option<String>,
    pub extended_dynamic_range: bool,
    pub window_colorspace: Option<String>,
    pub display: Option<u32>,
}

/// Active display rectangle in global point coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// Point bounds and milli-scale (`pixels / points * 1000`) for one display.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayModeBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale_milli: u32,
}

/// Probe a live window handle's presentation surface.
pub fn probe_surface(handle: RawWindowHandle) -> Result<SurfaceInfo, String> {
    #[cfg(target_os = "macos")]
    {
        macos::probe(handle)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = handle;
        Err("the surface declaration probe is only implemented on macOS".into())
    }
}

/// Active display rectangles, main display first.
pub fn active_displays() -> Vec<DisplayRect> {
    #[cfg(target_os = "macos")]
    {
        macos::displays()
    }
    #[cfg(not(target_os = "macos"))]
    {
        Vec::new()
    }
}

/// Live bounds and backing scale for a specific macOS `CGDirectDisplayID`.
#[cfg(target_os = "macos")]
pub fn display_mode_bounds(display_id: u32) -> Result<DisplayModeBounds, String> {
    macos::display_mode_bounds(display_id)
}

#[cfg(target_os = "macos")]
mod macos {
    use super::{DisplayModeBounds, DisplayRect, SurfaceInfo};
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject};
    use raw_window_handle::RawWindowHandle;
    use std::ffi::{c_void, CStr};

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
        fn CGDisplayCopyDisplayMode(display: u32) -> *const c_void;
        fn CGDisplayModeGetWidth(mode: *const c_void) -> usize;
        fn CGDisplayModeGetPixelWidth(mode: *const c_void) -> usize;
        fn CGDisplayModeRelease(mode: *const c_void);
        fn CGColorSpaceCopyName(space: *const c_void) -> *const c_void;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFStringGetCString(s: *const c_void, buf: *mut u8, size: isize, encoding: u32) -> bool;
        fn CFRelease(object: *const c_void);
    }

    const UTF8: u32 = 0x0800_0100;

    #[repr(C)]
    struct CGColorSpace {
        _opaque: [u8; 0],
    }

    // SAFETY: matches Objective-C runtime encoding for CGColorSpaceRef.
    unsafe impl objc2::encode::RefEncode for CGColorSpace {
        const ENCODING_REF: objc2::encode::Encoding =
            objc2::encode::Encoding::Pointer(&objc2::encode::Encoding::Struct("CGColorSpace", &[]));
    }

    pub(super) fn display_mode_bounds(display_id: u32) -> Result<DisplayModeBounds, String> {
        let mut ids = [0u32; 16];
        let mut count = 0;
        // SAFETY: output buffers are valid and sized for 16 display IDs.
        let error =
            unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) };
        if error != 0 {
            return Err(format!("CGGetActiveDisplayList returned CGError {error}"));
        }
        let active = &ids[..(count as usize).min(ids.len())];
        if !active.contains(&display_id) {
            return Err(format!(
                "display {display_id} is not among the {} active displays {active:?}",
                active.len()
            ));
        }
        // SAFETY: `display_id` is active; returned mode is released once below.
        let (r, points, pixels) = unsafe {
            let r = CGDisplayBounds(display_id);
            let mode = CGDisplayCopyDisplayMode(display_id);
            if mode.is_null() {
                return Err(format!(
                    "CGDisplayCopyDisplayMode returned null for display {display_id}"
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
            return Err(format!(
                "display {display_id} mode reports a zero point width"
            ));
        }
        let scale_milli = (pixels as f64 / points as f64 * 1000.0).round() as u32;
        Ok(DisplayModeBounds {
            x: r.x as i32,
            y: r.y as i32,
            width: r.width as u32,
            height: r.height as u32,
            scale_milli,
        })
    }

    pub(super) fn displays() -> Vec<DisplayRect> {
        let mut ids = [0u32; 16];
        let mut count = 0u32;
        // SAFETY: `ids` has room for 16 display IDs.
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
        let mut out: Vec<(bool, DisplayRect)> = bounds
            .into_iter()
            .map(|(id, r)| {
                (
                    id != main,
                    DisplayRect {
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

    fn colour_space_name(space: *const c_void) -> String {
        // SAFETY: `space` is a live CGColorSpaceRef; owned CFString released below.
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

    fn metal_layer<'a>(
        layer: &'a AnyObject,
        metal: &AnyClass,
        depth: u32,
    ) -> Option<&'a AnyObject> {
        // SAFETY: documented CALayer methods on a live layer tree.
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

    pub(super) fn probe(handle: RawWindowHandle) -> Result<SurfaceInfo, String> {
        let RawWindowHandle::AppKit(appkit) = handle else {
            return Err("the window is not an AppKit window".into());
        };
        let metal = AnyClass::get(c"CAMetalLayer").ok_or("CAMetalLayer class not found")?;
        // SAFETY: `ns_view` is live on the main thread during iced's `window::run`.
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
            Ok(SurfaceInfo {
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
