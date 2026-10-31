//! The float core: scene-referred linear-light pixels and the kernels that
//! work on them.
//!
//! [`LinearImage`] holds linear-light Rec.709 (D65 primaries, which equal the
//! sRGB primaries) as straight RGBA `f32`. Pixels enter through the
//! `from_*` constructors, which decode the sRGB transfer once, and leave
//! through [`LinearImage::to_srgb8`], which is the only place values are
//! clipped.
//!
//! The transfer function is the IEC 61966-2-1 piecewise sRGB curve. Decode is
//! `x <= 0.04045 ? x / 12.92 : ((x + 0.055) / 1.055)^2.4` and encode is
//! `v <= 0.0031308 ? 12.92 v : 1.055 v^(1/2.4) - 0.055`. JPEG and untagged PNG
//! files are sRGB-encoded, and the plan assumes sRGB for untagged rasters. sRGB
//! and Rec.709 share primaries, so only the transfer changes on the way in. It
//! is not the BT.709 OETF (a camera-side encoding that files are not stored
//! in) and not a pure 2.2 power (which misdecodes the linear toe near black).
//! It is the same curve as the private `srgb_to_linear` and `linear_to_srgb`
//! helpers in `ops.rs`, so the byte kernels and the float core agree on it.
//!
//! The type is the boundary between the byte kernels and the float kernels.
//! There is no way to view a [`LinearImage`] as bytes or to mutate its pixels
//! directly, so a byte kernel cannot be handed linear floats and a float kernel
//! cannot be handed gamma-encoded bytes.

use std::sync::OnceLock;

use crate::DecodedImage;

/// Why a [`LinearImage`] or a float kernel refused its input.
#[derive(Debug, thiserror::Error, Clone, PartialEq)]
pub enum LinearImageError {
    /// Width or height was zero.
    #[error("image dimensions must be non-zero, got {width}x{height}")]
    ZeroDimension {
        /// Requested width.
        width: u32,
        /// Requested height.
        height: u32,
    },

    /// `width * height * 4` does not fit in `usize`.
    #[error("image dimensions {width}x{height} overflow the address space")]
    SizeOverflow {
        /// Requested width.
        width: u32,
        /// Requested height.
        height: u32,
    },

    /// The buffer length does not match the dimensions.
    #[error("{width}x{height} needs {expected} elements, buffer has {actual}")]
    DimensionMismatch {
        /// Requested width.
        width: u32,
        /// Requested height.
        height: u32,
        /// Element count the dimensions require.
        expected: usize,
        /// Element count supplied.
        actual: usize,
    },

    /// An RGB channel was NaN or infinite. `index` is the pixel index.
    #[error("non-finite colour sample at pixel {index}")]
    NonFiniteSample {
        /// Index of the offending pixel.
        index: usize,
    },

    /// Alpha was non-finite or outside `0.0..=1.0`. `index` is the pixel index.
    #[error("alpha outside 0.0..=1.0 at pixel {index}")]
    AlphaOutOfRange {
        /// Index of the offending pixel.
        index: usize,
    },

    /// A kernel parameter (or a value derived from it) was NaN or infinite.
    #[error("parameter {name} is not finite: {value}")]
    NonFiniteParameter {
        /// Parameter name.
        name: &'static str,
        /// The offending value.
        value: f32,
    },
}

/// Scene-referred linear-light Rec.709 image: `f32` per channel, straight (not
/// premultiplied) RGBA, row-major, in display order.
///
/// Invariants, checked by every constructor and preserved by every kernel:
///
/// - width and height are non-zero;
/// - the pixel count is exactly `width * height`;
/// - every RGB channel is finite. It may exceed `1.0` or drop below `0.0`
///   during edits; clipping happens only in [`LinearImage::to_srgb8`];
/// - alpha is finite and in `0.0..=1.0`. Every float kernel leaves alpha
///   unchanged except text compositing, which draws over the image and may
///   raise alpha (the same exception `ops::composite_text` documents).
///
/// The fields are private and there is no mutable pixel accessor, no `Deref`
/// and no byte view. Byte kernels take `&mut [u8]` and so cannot receive a
/// `LinearImage`; float kernels take `&mut LinearImage` and so cannot receive
/// bytes:
///
/// ```compile_fail
/// let mut img = fotella_image::LinearImage::from_srgb8(1, 1, &[10, 20, 30, 255]).unwrap();
/// // A byte kernel cannot take a LinearImage.
/// fotella_image::sharpen(&mut img, 1, 1, 0.5);
/// ```
///
/// ```compile_fail
/// let mut bytes = vec![10u8, 20, 30, 255];
/// // A float kernel cannot take bytes.
/// let _ = fotella_image::linear::exposure(&mut bytes[..], 1.0);
/// ```
#[derive(Clone, PartialEq)]
pub struct LinearImage {
    width: u32,
    height: u32,
    pixels: Vec<[f32; 4]>,
}

impl std::fmt::Debug for LinearImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinearImage")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("pixel_count", &self.pixels.len())
            .finish()
    }
}

/// Decode one sRGB-encoded value in `0.0..=1.0` to linear light (f64).
pub(crate) fn srgb_decode(x: f64) -> f64 {
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

/// Encode linear light in `0.0..=1.0` to an sRGB-encoded value (f32).
fn srgb_encode(v: f32) -> f32 {
    if v <= 0.003_130_8 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

pub(crate) fn decode_table() -> &'static [f32; 256] {
    static TABLE: OnceLock<[f32; 256]> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut t = [0.0f32; 256];
        for (i, e) in t.iter_mut().enumerate() {
            *e = srgb_decode(i as f64 / 255.0) as f32;
        }
        t
    })
}

/// Validate dimensions and return the RGBA element count, before any
/// allocation.
fn checked_len(width: u32, height: u32) -> Result<usize, LinearImageError> {
    if width == 0 || height == 0 {
        return Err(LinearImageError::ZeroDimension { width, height });
    }
    (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or(LinearImageError::SizeOverflow { width, height })
}

impl LinearImage {
    /// Width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Row-major linear RGBA pixels, `width * height` of them.
    pub fn pixels(&self) -> &[[f32; 4]] {
        &self.pixels
    }

    /// Replace every pixel's RGB with `src`'s, keeping this image's alpha
    /// bit-identical. This is how an accelerator returns a kernel's result:
    /// `src` is checked for length and finite RGB before any pixel changes,
    /// so the invariants hold whatever the device computed.
    pub fn overwrite_rgb(&mut self, src: &[[f32; 4]]) -> Result<(), LinearImageError> {
        if src.len() != self.pixels.len() {
            return Err(LinearImageError::DimensionMismatch {
                width: self.width,
                height: self.height,
                expected: self.pixels.len() * 4,
                actual: src.len() * 4,
            });
        }
        if let Some(index) = src
            .iter()
            .position(|p| !(p[0].is_finite() && p[1].is_finite() && p[2].is_finite()))
        {
            return Err(LinearImageError::NonFiniteSample { index });
        }
        for (p, s) in self.pixels.iter_mut().zip(src) {
            p[..3].copy_from_slice(&s[..3]);
        }
        Ok(())
    }

    /// Mutable pixel access for in-crate float kernels. Not public, so the
    /// sealed public surface is unchanged.
    #[allow(dead_code)]
    pub(crate) fn pixels_mut(&mut self) -> &mut [[f32; 4]] {
        &mut self.pixels
    }

    /// Build without validating, for in-crate kernels that construct a new
    /// image (for example geometry). The caller upholds the invariants; they
    /// are only debug-asserted.
    #[allow(dead_code)]
    pub(crate) fn from_parts_unchecked(width: u32, height: u32, pixels: Vec<[f32; 4]>) -> Self {
        debug_assert!(width > 0 && height > 0, "zero dimension");
        debug_assert_eq!(
            pixels.len(),
            width as usize * height as usize,
            "pixel count must be width * height"
        );
        Self {
            width,
            height,
            pixels,
        }
    }

    /// Build from sRGB-encoded RGBA8. RGB goes through the sRGB EOTF via a
    /// 256-entry table; alpha is `a / 255` and is not transfer-encoded.
    pub fn from_srgb8(width: u32, height: u32, rgba: &[u8]) -> Result<Self, LinearImageError> {
        let expected = checked_len(width, height)?;
        if rgba.len() != expected {
            return Err(LinearImageError::DimensionMismatch {
                width,
                height,
                expected,
                actual: rgba.len(),
            });
        }
        let table = decode_table();
        let pixels = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| {
                [
                    table[p[0] as usize],
                    table[p[1] as usize],
                    table[p[2] as usize],
                    p[3] as f32 / 255.0,
                ]
            })
            .collect();
        Ok(Self {
            width,
            height,
            pixels,
        })
    }

    /// Build from sRGB-encoded RGBA16. RGB is `x / 65535` through the sRGB
    /// EOTF, computed per sample in f64; alpha is `a / 65535`.
    pub fn from_srgb16(width: u32, height: u32, rgba: &[u16]) -> Result<Self, LinearImageError> {
        let expected = checked_len(width, height)?;
        if rgba.len() != expected {
            return Err(LinearImageError::DimensionMismatch {
                width,
                height,
                expected,
                actual: rgba.len(),
            });
        }
        let dec = |v: u16| srgb_decode(v as f64 / 65535.0) as f32;
        let pixels = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| [dec(p[0]), dec(p[1]), dec(p[2]), p[3] as f32 / 65535.0])
            .collect();
        Ok(Self {
            width,
            height,
            pixels,
        })
    }

    /// Build from a decoded raster. [`DecodedImage`] is already in display
    /// order with its EXIF orientation applied, so the `LinearImage` is too.
    pub fn from_decoded(image: &DecodedImage) -> Result<Self, LinearImageError> {
        Self::from_srgb8(image.width, image.height, &image.rgba)
    }

    /// Build from already-linear straight RGBA, validating every invariant.
    pub fn from_linear_rgba(
        width: u32,
        height: u32,
        pixels: Vec<[f32; 4]>,
    ) -> Result<Self, LinearImageError> {
        let expected_channels = checked_len(width, height)?;
        let expected = expected_channels / 4;
        if pixels.len() != expected {
            return Err(LinearImageError::DimensionMismatch {
                width,
                height,
                expected,
                actual: pixels.len(),
            });
        }
        for (index, p) in pixels.iter().enumerate() {
            if !(p[0].is_finite() && p[1].is_finite() && p[2].is_finite()) {
                return Err(LinearImageError::NonFiniteSample { index });
            }
            if !(0.0..=1.0).contains(&p[3]) {
                return Err(LinearImageError::AlphaOutOfRange { index });
            }
        }
        Ok(Self {
            width,
            height,
            pixels,
        })
    }

    /// Encode to sRGB RGBA8 for the byte sinks (app preview and thumbnail).
    ///
    /// This is the one place values are clipped: linear RGB is clamped to
    /// `0.0..=1.0`, sent through the sRGB OETF and rounded. Alpha is
    /// `(a * 255).round()`.
    pub fn to_srgb8(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.pixels.len() * 4);
        for p in &self.pixels {
            for &c in &p[..3] {
                let e = srgb_encode(c.clamp(0.0, 1.0));
                out.push((e * 255.0).round().clamp(0.0, 255.0) as u8);
            }
            out.push((p[3] * 255.0).round().clamp(0.0, 255.0) as u8);
        }
        out
    }
}

/// Exposure in stops, applied to linear light.
///
/// Mirrors the byte `Exposure` op in `fotella-edit/src/render.rs`: the same
/// parameter (`stops`; the edit bounds `[-5, 5]` are enforced upstream by the
/// `OpKind` bounds, identity is `0`), the same gain expression
/// `2f32.powf(stops)`, applied per channel with no luma weighting, alpha
/// untouched. The one deliberate difference is that the gain multiplies linear
/// light rather than gamma-encoded bytes, and there is no clamp or rounding, so
/// one stop is a true doubling of light. Render v1 keeps the byte kernel
/// exactly; this kernel is not expected to reproduce its bytes.
///
/// A non-finite `stops`, or a gain that is not finite, returns
/// [`LinearImageError::NonFiniteParameter`] without touching any pixel. If a
/// product overflows to infinity (only possible with already-huge values) it
/// saturates to `f32::MAX.copysign(v)` so the finite invariant survives. Alpha
/// is bit-identical after the call.
pub fn exposure(image: &mut LinearImage, stops: f32) -> Result<(), LinearImageError> {
    if !stops.is_finite() {
        return Err(LinearImageError::NonFiniteParameter {
            name: "stops",
            value: stops,
        });
    }
    let gain = 2f32.powf(stops);
    if !gain.is_finite() {
        return Err(LinearImageError::NonFiniteParameter {
            name: "gain",
            value: gain,
        });
    }
    for p in &mut image.pixels {
        for c in &mut p[..3] {
            let out = *c * gain;
            *c = if out.is_finite() {
                out
            } else {
                f32::MAX.copysign(*c)
            };
        }
    }
    Ok(())
}
