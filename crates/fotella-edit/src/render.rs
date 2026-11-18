//! Render an [`EditStack`] onto an RGBA8 pixel buffer.
//!
//! The edit model in [`op`](crate::op) and [`record`](crate::record) is pure
//! data: it describes an edit without ever touching a pixel, which is what lets
//! the same stack drive a full render, a thumbnail, a preview, or an undo. This
//! module is the one place that turns that description into pixels. It is kept
//! deliberately free of hidden state and I/O. The round-11 and later tone,
//! colour and effect kernels live in `fotella-image`; they work in linear-light
//! sRGB and use CIE XYZ plus Bradford LMS where chromatic adaptation is
//! required. The four older kernels in this file (exposure, contrast, white
//! balance, saturation) work directly on gamma-encoded sRGB bytes. They are
//! frozen so saved sidecars render as they always have, not because they are
//! the canonical colour model, which is linear-light Rec.709; they migrate only
//! behind sidecar versioning.
//!
//! # Order
//!
//! Operations are applied in the canonical [`OpKind::ALL`] order: geometry
//! first (rotate, crop, straighten), then red eye (it reads source colours),
//! retouch (so every later op sees one healed photo) and
//! levels (auto contrast), then tone (exposure, contrast, fill light,
//! highlights, shadows), colour (legacy white balance, colour temperature,
//! neutral balance, saturation), and effects (sharpen, filtered black and
//! white, focal black and white, graduated tint, sepia, tint, soft focus, glow,
//! film grain, text). Soft focus then glow are whole-buffer blurs placed after all
//! colour work (glow after soft focus so the bloom is not blurred twice).
//! Text composites last, over the whole finished buffer, so its fixed colours
//! are never toned, blurred or grained.
//! Geometry first means
//! the pixel maths runs over exactly the pixels the user kept. Film grain is
//! last so sharpening never sharpens its noise. Position-dependent operations
//! (focal black and white, graduated tint) read their place in the whole image from a [`Band`],
//! which lets a caller render the non-geometry stages in horizontal row bands.
//!
//! # Dimensions
//!
//! Geometry changes the buffer size. A 90 or 270 degree rotate swaps width and
//! height; a crop shrinks to the cropped rectangle; a straighten rotates about
//! the centre and grows the canvas to the rotated bounding box, filling the
//! corners it exposes with transparent pixels. `apply` therefore returns the
//! new `(width, height)` alongside the buffer rather than assuming the input
//! dimensions survived.
//!
//! # Retouch
//!
//! Retouch patches are stored in the original frame, before any geometry, so
//! they stay on their blemish when the crop, rotate or straighten changes. A
//! [`FrameMap`] carries a point from the original frame into the rendered one
//! and back. Retouch is a whole-buffer op that also needs the original frame's
//! size, so a caller rendering in stages runs it with [`apply_retouch`] and the
//! full stack, never through [`apply_band`]. A patch whose source the current
//! geometry has cut away is reported by [`retouch_status`] and is not healed
//! from whatever pixels happen to be nearest.

use crate::backend::{
    cpu_node, decl, pixel_kernel, Backends, IDENTITY_RUNS_NOTHING, TILED_PATH_IS_CPU,
};
use crate::error::{EditError, Result};
use crate::op::{Band, CropRect, Flip, Op, OpKind, Patch, RetouchStack, Rotate};
use crate::record::EditStack;
use crate::version::{RenderVersion, StackRecord};
use fotella_core::backend::{BackendRecord, ExecutedNode, GpuMemory, NodeStage, Ran};
use fotella_core::cancel::{AdmissionError, AdmissionMode, AdmissionRequest};
use fotella_core::ComputeBackend;
use fotella_core::{CancelToken, MemoryError, MemoryGovernor, MemoryKind, MemoryLease};
use fotella_image::float::{composite, effects, geometry, tone};
use fotella_image::linear::LinearImage;
use fotella_image::ops as pixel;

/// A stable identity for a source photo, used to seed film grain.
///
/// Derived from the file's path and length rather than from decoded pixels, so a
/// thumbnail preview and a full-size export of the same photo grain identically,
/// and moving an earlier operation in the stack cannot reshuffle the grain.
pub fn source_fingerprint(path: &std::path::Path) -> Option<u64> {
    let len = std::fs::metadata(path).ok()?.len();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in path
        .as_os_str()
        .as_encoded_bytes()
        .iter()
        .chain(len.to_le_bytes().iter())
    {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    Some(hash)
}

/// A move-stable identity for new versioned records.
///
/// This hashes the photo bytes and length in bounded chunks. The legacy
/// [`source_fingerprint`] remains unchanged so V1 records keep their frozen,
/// path-derived grain field.
pub fn intrinsic_source_fingerprint(path: &std::path::Path) -> Option<u64> {
    use std::io::Read;

    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut chunk = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut chunk).ok()?;
        if read == 0 {
            break;
        }
        for byte in &chunk[..read] {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    for byte in len.to_le_bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    Some(hash)
}

/// Select the grain identity from the stored render record.
///
/// V1 remains path-derived so existing records keep their frozen grain field.
/// V2 and V3 use the source contents, so moving a photo does not change its
/// grain. The app and gallery should use this in place of
/// [`source_fingerprint`] whenever they have the record available.
pub fn source_identity(record: &StackRecord, path: &std::path::Path) -> Option<u64> {
    match record {
        StackRecord::V1(_) => source_fingerprint(path),
        StackRecord::V2(_) | StackRecord::V3(_) => intrinsic_source_fingerprint(path),
    }
}

/// Apply `stack` to an RGBA8 buffer and return the rendered buffer with its
/// (possibly changed) dimensions.
///
/// `rgba` must be row-major RGBA8 of length `width * height * 4`. The returned
/// buffer is the same format. Geometry is applied before tone and colour, in
/// the canonical [`OpKind::ALL`] order.
///
/// A no-op stack (empty, or holding only identity ops, which the stack never
/// stores) returns the input dimensions and a copy of the input pixels
/// unchanged. The function never panics on a well-formed buffer: a crop is
/// clamped to at least one pixel, and a degenerate input (zero area or a
/// length that does not match the dimensions) is returned as-is.
pub fn apply(
    stack: &EditStack,
    width: u32,
    height: u32,
    rgba: &[u8],
    source_id: u64,
) -> (u32, u32, Vec<u8>) {
    // Guard against a buffer whose length does not match its claimed
    // dimensions: render nothing rather than index out of bounds.
    if (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4)
        != rgba.len()
        || width == 0
        || height == 0
    {
        return (width, height, rgba.to_vec());
    }

    let mut w = width;
    let mut h = height;
    let mut buf = rgba.to_vec();

    // Geometry first, in canonical order: rotate, flip, crop, straighten.
    for op in stack.ops() {
        match op {
            Op::Rotate(r) => {
                let (nw, nh, nb) = rotate(w, h, &buf, r);
                w = nw;
                h = nh;
                buf = nb;
            }
            Op::Flip(f) => buf = flip(w, h, &buf, f),
            Op::Crop(rect) => {
                let (nw, nh, nb) = crop(w, h, &buf, rect);
                w = nw;
                h = nh;
                buf = nb;
            }
            Op::Straighten(deg) => {
                let (nw, nh, nb) = straighten(w, h, &buf, deg, stack.parity());
                w = nw;
                h = nh;
                buf = nb;
            }
            // Tone and colour are applied below, after geometry.
            _ => {}
        }
    }

    let frame = FrameMap::new(stack, width, height);
    apply_in_place(
        stack,
        &mut buf,
        w,
        h,
        source_id,
        Band::whole(h),
        Some(&frame),
    );

    (w, h, buf)
}

/// A frozen V1 render whose memory grant stays live through output encoding.
///
/// The grant is the output frame alone (`4 * width * height` bytes). The
/// larger lease that covered `apply` is given back before this value returns.
pub struct LeasedV1Render {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    _lease: MemoryLease,
}

/// Safety margin on the measured `apply` peak, as a fraction: 5 over 4 is 25
/// percent. The harness read kernel peak resident memory on one machine
/// (see `docs/reviews/2026-11-10-wi12-apply-rss-ledger.md`). Allocator and
/// platform differences move that figure, so the margin sits on the whole peak.
const V1_APPLY_MARGIN: (u64, u64) = (5, 4);

/// Peak charge of a stack that holds a blur-class op (Soft Focus or Glow), in
/// tenths of the frame bytes `P` (`4 * w * h` after geometry). Measured at
/// 10.0 P alone and 11.5 P in the mixed stack, so 12.0 P.
const V1_BLUR_TENTHS: u64 = 120;

/// Peak charge of Sharpen, in tenths of `P`. Two linear planes of twelve bytes
/// a pixel plus the frame is 7.0 P by construction and 6.5 to 7.0 P measured.
const V1_SHARPEN_TENTHS: u64 = 80;

/// Peak charge of a Text op, in tenths of `P`. Measured at 1.1 to 1.2 P for a
/// default box. The masks are bounded by the frame: a frame-sized window holds
/// at most about 2.5 P of masks (`text::mask_bytes`), so 4.0 P covers it.
const V1_TEXT_TENTHS: u64 = 40;

/// Peak charge of a frame that scales the photo down (Polaroid, Drop Shadow,
/// Museum Matte), in tenths of `P`: the frame plus the copy it samples from.
const V1_FRAME_TENTHS: u64 = 20;

/// What the frozen V1 renderer needs to run one stack on one frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V1ApplyPlan {
    /// The peak of `apply` above the input buffer the caller already holds,
    /// with the safety margin. The caller leases this for the duration.
    pub peak_bytes: u64,
    /// The size of the frame `apply` returns.
    pub output_width: u32,
    pub output_height: u32,
    /// `4 * output_width * output_height`: what stays resident afterwards.
    pub output_bytes: u64,
}

fn rgba_bytes(width: u32, height: u32) -> std::result::Result<u64, MemoryError> {
    u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or(MemoryError::ArithmeticOverflow {
            context: "V1 render frame bytes",
        })
}

/// Plan the peak resident memory of [`apply`] for `stack` on a `width` by
/// `height` frame, charging only the buffers the stack uses.
///
/// `apply` clones its input, then runs each geometry op into a new buffer
/// (input and output live together), then runs the pixel ops in place. A blur,
/// Sharpen or Text op adds scratch on top of the post-geometry frame. The peak
/// is the largest of those phases, not their sum, because each buffer drops
/// before the next phase. The input the caller passes is not counted.
pub fn plan_v1_apply(
    stack: &EditStack,
    width: u32,
    height: u32,
) -> std::result::Result<V1ApplyPlan, MemoryError> {
    let overflow = || MemoryError::ArithmeticOverflow {
        context: "V1 render conservative peak",
    };
    let (mut w, mut h) = (width, height);
    let mut live = rgba_bytes(w, h)?;
    // The clone `apply` makes first.
    let mut peak = live;
    if width == 0 || height == 0 {
        return Ok(V1ApplyPlan {
            peak_bytes: peak,
            output_width: w,
            output_height: h,
            output_bytes: live,
        });
    }
    for op in stack.ops() {
        let (nw, nh) = match op {
            Op::Rotate(r) => match r {
                Rotate::Cw90 | Rotate::Cw270 => (h, w),
                Rotate::None | Rotate::Cw180 => (w, h),
            },
            Op::Crop(rect) => {
                let (_, _, cw, ch) = crop_bounds(w, h, rect);
                (cw as u32, ch as u32)
            }
            Op::Straighten(deg) if deg != 0.0 => {
                let (sin, cos) = (deg as f64).to_radians().sin_cos();
                straighten_size(w, h, sin, cos, stack.parity())
            }
            Op::Straighten(_) => (w, h),
            _ => continue,
        };
        let next = rgba_bytes(nw, nh)?;
        peak = peak.max(live.checked_add(next).ok_or_else(overflow)?);
        live = next;
        w = nw;
        h = nh;
    }
    let scaled = |tenths: u64| -> std::result::Result<u64, MemoryError> {
        Ok(live.checked_mul(tenths).ok_or_else(overflow)? / 10)
    };
    for op in stack.ops() {
        let tenths = match op {
            Op::SoftFocus(_)
            | Op::Glow(_)
            | Op::PencilSketch(_)
            | Op::Soften(_)
            | Op::Orton(_)
            | Op::Hdr(_)
            | Op::Holga(_)
            | Op::FocalZoom(_) => V1_BLUR_TENTHS,
            Op::Sharpen(_) | Op::Neon(_) | Op::ComicBook(_) => V1_SHARPEN_TENTHS,
            Op::Text(_) => V1_TEXT_TENTHS,
            Op::Polaroid(_) | Op::DropShadow(_) | Op::MuseumMatte(_) => V1_FRAME_TENTHS,
            _ => continue,
        };
        peak = peak.max(scaled(tenths)?);
    }
    let (num, den) = V1_APPLY_MARGIN;
    let peak_bytes = peak.checked_mul(num).ok_or_else(overflow)?.div_ceil(den);
    Ok(V1ApplyPlan {
        peak_bytes,
        output_width: w,
        output_height: h,
        output_bytes: live,
    })
}

/// Why a governed V1 render did not run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum V1RenderError {
    /// The render does not fit the memory budget even after the governor
    /// released cached thumbnails and previews.
    Refused {
        width: u32,
        height: u32,
        needed_bytes: u64,
        budget_bytes: u64,
        cause: MemoryError,
    },
    /// The wait for memory or for the job gate ended without an answer.
    Wait(String),
    /// A byte calculation overflowed.
    Memory(MemoryError),
}

impl std::fmt::Display for V1RenderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused {
                width,
                height,
                needed_bytes,
                budget_bytes,
                ..
            } => write!(
                f,
                "This photo is {width} by {height} pixels. Rendering it needs {needed_bytes} bytes ({} MiB) of memory, and the memory budget is {budget_bytes} bytes ({} MiB). To export it, raise the memory budget in Settings.",
                needed_bytes.div_ceil(1 << 20),
                budget_bytes / (1 << 20),
            ),
            Self::Wait(reason) => write!(f, "the render could not start: {reason}"),
            Self::Memory(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for V1RenderError {}

impl From<MemoryError> for V1RenderError {
    fn from(error: MemoryError) -> Self {
        Self::Memory(error)
    }
}

/// Run the frozen V1 byte renderer only after its op-aware peak has been
/// admitted by the governor.
///
/// Admission goes through [`MemoryGovernor::admit`], so a shortfall first asks
/// the registered caches to release (`relieve_pressure`), then takes exclusivity
/// and relieves again, before it refuses. The peak lease from
/// [`plan_v1_apply`] covers `apply` alone. When `apply` returns, the lease
/// shrinks to the output frame (`4 * width * height`) and stays in the returned
/// value, so encoding cannot overlap the render with an unaccounted resident
/// output. The output bytes are the bytes `apply` returns, unchanged.
pub fn apply_v1_export_governed(
    stack: &EditStack,
    width: u32,
    height: u32,
    rgba: &[u8],
    source_id: u64,
    governor: &MemoryGovernor,
) -> std::result::Result<LeasedV1Render, V1RenderError> {
    let plan = plan_v1_apply(stack, width, height)?;
    let cancel = CancelToken::new();
    let permit = governor
        .admit(
            AdmissionRequest {
                peak_bytes: plan.peak_bytes,
                mode: AdmissionMode::Shared,
            },
            &cancel,
        )
        .map_err(|error| match error {
            AdmissionError::Refused(cause) => V1RenderError::Refused {
                width,
                height,
                needed_bytes: plan.peak_bytes,
                budget_bytes: governor.budget_bytes(),
                cause,
            },
            other => V1RenderError::Wait(other.to_string()),
        })?;
    let mut lease = permit.lease(MemoryKind::CpuPixels, plan.peak_bytes)?;
    let (width, height, rgba) = {
        let _unit = permit
            .unit(&cancel)
            .map_err(|error| V1RenderError::Wait(error.to_string()))?;
        apply(stack, width, height, rgba, source_id)
    };
    // `apply` has dropped its scratch. Only the output frame stays resident.
    lease.shrink_to(plan.output_bytes.min(lease.bytes()));
    // Dropping the permit seals it: the parent keeps reserved only what the
    // output lease still holds.
    drop(permit);
    Ok(LeasedV1Render {
        width,
        height,
        rgba,
        _lease: lease,
    })
}

/// Apply the non-geometry stages of `stack` in place to a band of whole rows.
///
/// `rgba` is rows `band.top..band.top + height` of an image `band.full_height`
/// tall, `width` pixels wide, row-major RGBA8 of length `width * height * 4`.
/// Position-dependent operations such as focal black and white read their place
/// from `band`, so banding them gives the same bytes as one whole-image pass.
/// Geometry operations are skipped: a band of rows cannot be rotated, cropped or
/// straightened alone, so callers band only the non-geometry stages. Kernels
/// that look at neighbouring rows (sharpen) see only the band's own rows.
/// `SoftFocus`, `Glow` and `Text` are whole-buffer ops that callers must not band:
/// run them as a separate pass over the whole image (debug builds assert).
/// `Retouch` is whole-buffer too and also needs the original frame, so it is
/// never run here: use [`apply_retouch`] (debug builds assert). A
/// degenerate input (zero area or a mismatched length) is left untouched.
pub fn apply_band(
    stack: &EditStack,
    width: u32,
    height: u32,
    rgba: &mut [u8],
    source_id: u64,
    band: Band,
) {
    if (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4)
        != rgba.len()
        || width == 0
        || height == 0
    {
        return;
    }
    apply_in_place(stack, rgba, width, height, source_id, band, None);
}

/// Tone, colour and effects, in place, dimensions unchanged. `frame` maps the
/// original frame into this buffer for retouch; without it retouch is skipped.
fn apply_in_place(
    stack: &EditStack,
    buf: &mut [u8],
    w: u32,
    h: u32,
    source_id: u64,
    band: Band,
    frame: Option<&FrameMap>,
) {
    for op in stack.ops() {
        match op {
            Op::RedEye(r) => {
                pixel::red_eye_with(buf, w, band, r.strength(), r.regions(), stack.parity())
            }
            // A patch reads a source disc anywhere in the photo, so like the
            // blurs it must never see a band, and it needs the original frame.
            Op::Retouch(r) => {
                debug_assert!(
                    band.top == 0 && band.full_height == h && frame.is_some(),
                    "Retouch is a whole-buffer op and must not be banded"
                );
                if let Some(frame) = frame {
                    heal(frame, &r, buf, w, h);
                }
            }
            Op::Levels(l) => pixel::levels(buf, l.black(), l.white()),
            Op::Exposure(stops) => exposure(buf, stops),
            Op::Contrast(mult) => contrast(buf, mult),
            Op::WhiteBalance(shift) => white_balance(buf, shift),
            Op::Saturation(mult) => saturation(buf, mult),
            Op::FillLight(amount) => pixel::fill_light_with(buf, amount, stack.parity()),
            Op::Highlights(amount) => pixel::highlights_with(buf, amount, stack.parity()),
            Op::Shadows(amount) => pixel::shadows_with(buf, amount, stack.parity()),
            Op::ColorTemperature(amount) => {
                pixel::color_temperature_with(buf, amount, stack.parity());
            }
            Op::NeutralBalance(balance) => {
                pixel::neutral_balance_with(buf, balance, stack.parity());
            }
            Op::Sharpen(amount) => pixel::sharpen(buf, w, h, amount),
            Op::FilteredBw(f) => pixel::filtered_bw(buf, f.color(), f.amount()),
            Op::FocalBw(f) => {
                pixel::focal_bw(
                    buf,
                    w,
                    band,
                    f.amount(),
                    f.size(),
                    f.sharpness(),
                    f.centre(),
                );
            }
            Op::GraduatedTint(g) => {
                pixel::graduated_tint(
                    buf,
                    w,
                    band,
                    g.color(),
                    g.amount(),
                    g.shade(),
                    g.feather(),
                    g.split(),
                );
            }
            // SoftFocus and Glow are whole-buffer neighbourhood ops: they blur
            // across rows, so they must never see a band.
            Op::SoftFocus(s) => {
                debug_assert!(
                    band.top == 0 && band.full_height == h,
                    "SoftFocus is a whole-buffer op and must not be banded"
                );
                pixel::soft_focus_with(
                    buf,
                    w,
                    h,
                    s.amount(),
                    s.size(),
                    s.sharpness(),
                    s.centre(),
                    stack.parity(),
                );
            }
            Op::Glow(g) => {
                debug_assert!(
                    band.top == 0 && band.full_height == h,
                    "Glow is a whole-buffer op and must not be banded"
                );
                pixel::glow(buf, w, h, g.intensity(), g.radius());
            }
            Op::Sepia(amount) => pixel::sepia_with(buf, amount, stack.parity()),
            Op::Warmify(amount) => pixel::warmify(buf, amount),
            Op::Invert(amount) => pixel::invert(buf, amount),
            Op::Posterize(levels) => pixel::posterize(buf, levels),
            // Pixelate reads whole cells that can cross a band's edge, so like
            // the blurs it must never see a band.
            Op::Pixelate(fraction) => {
                debug_assert!(
                    band.top == 0 && band.full_height == h,
                    "Pixelate is a whole-buffer op and must not be banded"
                );
                pixel::pixelate(buf, w, h, fraction);
            }
            Op::Vignette(v) => pixel::vignette(buf, w, band, v.amount(), v.size(), v.color()),
            Op::Infrared(amount) => pixel::infrared(buf, amount),
            Op::HeatMap(amount) => pixel::heat_map(buf, amount),
            Op::DuoTone(amount) => pixel::duo_tone(buf, amount),
            // Pencil Sketch, Neon and Comic Book read neighbouring rows, so
            // like the blurs they must never see a band.
            Op::PencilSketch(amount) => {
                debug_assert!(
                    band.top == 0 && band.full_height == h,
                    "Pencil Sketch is a whole-buffer op and must not be banded"
                );
                pixel::pencil_sketch(buf, w, h, amount);
            }
            Op::Neon(amount) => {
                debug_assert!(
                    band.top == 0 && band.full_height == h,
                    "Neon is a whole-buffer op and must not be banded"
                );
                pixel::neon(buf, w, h, amount);
            }
            Op::ComicBook(amount) => {
                debug_assert!(
                    band.top == 0 && band.full_height == h,
                    "Comic Book is a whole-buffer op and must not be banded"
                );
                pixel::comic_book(buf, w, h, amount);
            }
            Op::Boost(amount) => {
                fotella_image::looks::local_look(buf, fotella_image::LocalLook::Boost, amount)
            }
            Op::CrossProcess(amount) => {
                fotella_image::looks::local_look(
                    buf,
                    fotella_image::LocalLook::CrossProcess,
                    amount,
                );
            }
            Op::Sixties(amount) => {
                fotella_image::looks::local_look(buf, fotella_image::LocalLook::Sixties, amount)
            }
            // Lomo reads its place in the frame from the band, like Vignette.
            Op::Lomo(amount) => fotella_image::looks::lomo(buf, w, band, amount),
            // The blurred-blend looks and Focal Zoom read neighbouring rows,
            // so like the blurs they must never see a band.
            Op::Soften(_) | Op::Orton(_) | Op::Hdr(_) | Op::Holga(_) => {
                debug_assert!(
                    band.top == 0 && band.full_height == h,
                    "a blurred-blend look is a whole-buffer op and must not be banded"
                );
                if let Some((look, amount)) = blur_look_of(&op) {
                    fotella_image::looks::blur_look(buf, w, h, look, amount);
                }
            }
            Op::FocalZoom(amount) => {
                debug_assert!(
                    band.top == 0 && band.full_height == h,
                    "Focal Zoom is a whole-buffer op and must not be banded"
                );
                fotella_image::looks::focal_zoom(buf, w, h, amount);
            }
            // Border and Cinemascope colour pixels by their place in the frame
            // and so may be banded; the others scale the photo down and need
            // the whole frame and a copy of it.
            Op::Border(_)
            | Op::Polaroid(_)
            | Op::DropShadow(_)
            | Op::MuseumMatte(_)
            | Op::Cinemascope(_) => {
                if let Some(layout) = op.frame_layout(w, band.full_height) {
                    debug_assert!(
                        !layout.resamples() || (band.top == 0 && band.full_height == h),
                        "a frame that scales the photo is a whole-buffer op and must not be banded"
                    );
                    pixel::frame(buf, w, band, &layout);
                }
            }
            Op::Tint(tint) => pixel::tint_with(buf, tint.color(), tint.amount(), stack.parity()),
            Op::FilmGrain(grain) => {
                pixel::film_grain_with(
                    buf,
                    w,
                    h,
                    grain.amount(),
                    grain.seed(),
                    source_id,
                    stack.parity(),
                );
            }
            // Text reads its position in the whole image and a turned glyph
            // crosses rows, so like the blurs it must never see a band.
            Op::Text(text) => {
                debug_assert!(
                    band.top == 0 && band.full_height == h,
                    "Text is a whole-buffer op and must not be banded"
                );
                crate::text::render_text(buf, w, h, &text);
            }
            _ => {}
        }
    }
}

/// Run the stack's retouch patches in place over `buf`, the photo after
/// geometry and red eye, `w` by `h`. The stack's own geometry and the size of
/// the original frame it was rendered from, `original_width` by
/// `original_height`, place each patch. Returns each patch's status in order;
/// a patch whose target or source is wholly unavailable is skipped.
///
/// This is the staged-render entry for callers that run retouch apart from
/// [`apply`]; `apply` itself runs it in its place in the order. A stack without
/// retouch, a buffer whose size is not what the geometry produces, or a
/// degenerate buffer is left untouched.
pub fn apply_retouch(
    stack: &EditStack,
    original_width: u32,
    original_height: u32,
    buf: &mut [u8],
    w: u32,
    h: u32,
) -> Vec<PatchStatus> {
    let Some(Op::Retouch(r)) = stack.get(OpKind::Retouch) else {
        return Vec::new();
    };
    if original_width == 0
        || original_height == 0
        || (w as usize).saturating_mul(h as usize).saturating_mul(4) != buf.len()
    {
        return Vec::new();
    }
    let frame = FrameMap::new(stack, original_width, original_height);
    heal(&frame, &r, buf, w, h)
}

/// Where each of the stack's retouch patches lands in the frame its geometry
/// renders, for a photo `original_width` by `original_height`: whether its
/// target and source discs are wholly, partly or not at all on the photo.
/// Empty when the stack has no retouch.
pub fn retouch_status(
    stack: &EditStack,
    original_width: u32,
    original_height: u32,
) -> Vec<PatchStatus> {
    let Some(Op::Retouch(r)) = stack.get(OpKind::Retouch) else {
        return Vec::new();
    };
    let frame = FrameMap::new(stack, original_width.max(1), original_height.max(1));
    r.patches().iter().map(|p| frame.status(p)).collect()
}

fn heal(frame: &FrameMap, r: &RetouchStack, buf: &mut [u8], w: u32, h: u32) -> Vec<PatchStatus> {
    let statuses: Vec<PatchStatus> = r.patches().iter().map(|p| frame.status(p)).collect();
    if frame.current_size() != (w, h) {
        debug_assert!(false, "retouch frame does not match the buffer");
        return statuses;
    }
    for (p, status) in r.patches().iter().zip(&statuses) {
        if status.heals() {
            let kernel = if r.adapts() {
                pixel::retouch_patch_adapted
            } else {
                pixel::retouch_patch
            };
            kernel(
                buf,
                w,
                h,
                frame.to_current(p.target()),
                frame.to_current(p.source()),
                frame.radius_px(p.radius()),
                p.feather(),
                p.opacity(),
            );
        }
    }
    statuses
}

/// How much of a patch disc lies on the rendered photo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Coverage {
    /// The whole disc.
    Full,
    /// Part of it: off the edge, or over a transparent straighten corner.
    Partial,
    /// None of it: the geometry has cut it away.
    None,
}

/// Where a retouch patch's two discs land in the rendered frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PatchStatus {
    /// The disc being healed.
    pub target: Coverage,
    /// The disc being copied from.
    pub source: Coverage,
}

impl PatchStatus {
    /// Whether the patch heals anything. A patch with no source left is not
    /// healed from the nearest pixels instead; it is skipped and flagged.
    pub fn heals(&self) -> bool {
        self.target != Coverage::None && self.source != Coverage::None
    }
}

/// Maps points between the original frame (the decoded photo before any
/// geometry) and the frame a stack's rotate, crop and straighten render, using
/// exactly the pixel arithmetic [`apply`] uses. Points in the original frame
/// are fractions of its width and height; points in the rendered frame are
/// continuous pixel coordinates, pixel `i` covering `i..i + 1`. No geometry op
/// scales, so a length in pixels is the same in both.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameMap {
    original: (u32, u32),
    rotate: Rotate,
    /// The mirror applied to the turned frame.
    flip: Flip,
    /// Turned frame size, which the mirror reflects about.
    turned: (u32, u32),
    /// Crop origin in the turned frame and the cropped size.
    crop: (u32, u32, u32, u32),
    /// Sine and cosine of the straighten angle, when there is one.
    straighten: Option<(f64, f64)>,
    /// Scale of the parity straighten: the rotated photo is zoomed about the
    /// centre by this factor, and the frame keeps its size. One otherwise.
    zoom: f64,
    /// Whether the parity (size-keeping) straighten renders the frame.
    parity: bool,
    current: (u32, u32),
}

impl FrameMap {
    /// The map for `stack`'s geometry over a photo `width` by `height`.
    pub fn new(stack: &EditStack, width: u32, height: u32) -> Self {
        Self::from_ops(&stack.ops(), width, height, stack.parity())
    }

    /// The same geometry map for either render version's canonical ops.
    fn from_ops(ops: &[Op], width: u32, height: u32, parity: bool) -> Self {
        let (width, height) = (width.max(1), height.max(1));
        let rotate = match ops.iter().find(|op| op.kind() == OpKind::Rotate) {
            Some(Op::Rotate(r)) => *r,
            _ => Rotate::None,
        };
        let turned = match rotate {
            Rotate::Cw90 | Rotate::Cw270 => (height, width),
            Rotate::None | Rotate::Cw180 => (width, height),
        };
        let flip = match ops.iter().find(|op| op.kind() == OpKind::Flip) {
            Some(Op::Flip(f)) => *f,
            _ => Flip::NONE,
        };
        let crop = match ops.iter().find(|op| op.kind() == OpKind::Crop) {
            Some(Op::Crop(rect)) => {
                let (x0, y0, cw, ch) = crop_bounds(turned.0, turned.1, *rect);
                (x0 as u32, y0 as u32, cw as u32, ch as u32)
            }
            _ => (0, 0, turned.0, turned.1),
        };
        let (straighten, zoom, current) =
            match ops.iter().find(|op| op.kind() == OpKind::Straighten) {
                Some(Op::Straighten(deg)) if *deg != 0.0 => {
                    let (sin, cos) = (*deg as f64).to_radians().sin_cos();
                    let zoom = if parity {
                        geometry::straighten_zoom(crop.2, crop.3, *deg)
                    } else {
                        1.0
                    };
                    (
                        Some((sin, cos)),
                        zoom,
                        straighten_size(crop.2, crop.3, sin, cos, parity),
                    )
                }
                _ => (None, 1.0, (crop.2, crop.3)),
            };
        Self {
            original: (width, height),
            rotate,
            flip,
            turned,
            crop,
            straighten,
            zoom,
            parity,
            current,
        }
    }

    /// The rendered frame's size in pixels.
    pub fn current_size(&self) -> (u32, u32) {
        self.current
    }

    /// A radius stored as a fraction of half the original frame's longer side,
    /// in pixels.
    pub fn radius_px(&self, radius: f32) -> f64 {
        radius as f64 * 0.5 * self.original.0.max(self.original.1) as f64
    }

    /// The inverse of [`radius_px`](Self::radius_px).
    pub fn radius_fraction(&self, px: f64) -> f32 {
        (px / (0.5 * self.original.0.max(self.original.1) as f64)) as f32
    }

    /// A point in the original frame, as fractions, in rendered pixels.
    pub fn to_current(&self, p: [f32; 2]) -> [f64; 2] {
        let (ow, oh) = (self.original.0 as f64, self.original.1 as f64);
        let (x, y) = (p[0] as f64 * ow, p[1] as f64 * oh);
        let (x, y) = match self.rotate {
            Rotate::None => (x, y),
            Rotate::Cw90 => (oh - y, x),
            Rotate::Cw180 => (ow - x, oh - y),
            Rotate::Cw270 => (y, ow - x),
        };
        let (tw, th) = (self.turned.0 as f64, self.turned.1 as f64);
        let (x, y) = (
            if self.flip.h { tw - x } else { x },
            if self.flip.v { th - y } else { y },
        );
        let (x, y) = (x - self.crop.0 as f64, y - self.crop.1 as f64);
        match self.straighten {
            None => [x, y],
            Some((sin, cos)) => {
                let (sx, sy) = (x - self.crop.2 as f64 / 2.0, y - self.crop.3 as f64 / 2.0);
                [
                    (sx * cos - sy * sin) * self.zoom + self.current.0 as f64 / 2.0,
                    (sx * sin + sy * cos) * self.zoom + self.current.1 as f64 / 2.0,
                ]
            }
        }
    }

    /// A point in rendered pixels, as fractions of the original frame. The
    /// inverse of [`to_current`](Self::to_current); a point off the photo maps
    /// to fractions outside `[0, 1]`.
    pub fn to_original(&self, p: [f64; 2]) -> [f64; 2] {
        let [x, y] = self.unstraighten(p);
        let (x, y) = (x + self.crop.0 as f64, y + self.crop.1 as f64);
        let (tw, th) = (self.turned.0 as f64, self.turned.1 as f64);
        let (x, y) = (
            if self.flip.h { tw - x } else { x },
            if self.flip.v { th - y } else { y },
        );
        let (ow, oh) = (self.original.0 as f64, self.original.1 as f64);
        let (x, y) = match self.rotate {
            Rotate::None => (x, y),
            Rotate::Cw90 => (y, oh - x),
            Rotate::Cw180 => (ow - x, oh - y),
            Rotate::Cw270 => (ow - y, x),
        };
        [x / ow, y / oh]
    }

    /// A rendered point in the cropped frame, before straighten.
    fn unstraighten(&self, p: [f64; 2]) -> [f64; 2] {
        match self.straighten {
            None => p,
            Some((sin, cos)) => {
                let (rx, ry) = (
                    p[0] - self.current.0 as f64 / 2.0,
                    p[1] - self.current.1 as f64 / 2.0,
                );
                [
                    (rx * cos + ry * sin) / self.zoom + self.crop.2 as f64 / 2.0,
                    (-rx * sin + ry * cos) / self.zoom + self.crop.3 as f64 / 2.0,
                ]
            }
        }
    }

    /// Whether a rendered point shows photo: inside the frame and, after a
    /// straighten, not in a transparent corner.
    fn shows_photo(&self, p: [f64; 2]) -> bool {
        let (w, h) = (self.current.0 as f64, self.current.1 as f64);
        if !(0.0..w).contains(&p[0]) || !(0.0..h).contains(&p[1]) {
            return false;
        }
        if self.straighten.is_none() {
            return true;
        }
        // Straighten samples transparent outside the source pixel centres.
        let [x, y] = self.unstraighten(p);
        let (cw, ch) = (self.crop.2 as f64, self.crop.3 as f64);
        (0.5..=cw - 0.5).contains(&x) && (0.5..=ch - 0.5).contains(&y)
    }

    /// How much of the disc of `radius` pixels about `centre` shows photo,
    /// probed at 49 points: a 9 by 9 grid across the disc, kept inside it.
    fn coverage(&self, centre: [f64; 2], radius: f64) -> Coverage {
        let (mut on, mut off) = (0, 0);
        for j in -4i32..=4 {
            for i in -4i32..=4 {
                if i * i + j * j > 16 {
                    continue;
                }
                let p = [
                    centre[0] + radius * f64::from(i) / 4.0,
                    centre[1] + radius * f64::from(j) / 4.0,
                ];
                if self.shows_photo(p) {
                    on += 1;
                } else {
                    off += 1;
                }
            }
        }
        match (on, off) {
            (0, _) => Coverage::None,
            (_, 0) => Coverage::Full,
            _ => Coverage::Partial,
        }
    }

    /// Where `patch` lands in the rendered frame.
    pub fn status(&self, patch: &Patch) -> PatchStatus {
        let r = self.radius_px(patch.radius());
        PatchStatus {
            target: self.coverage(self.to_current(patch.target()), r),
            source: self.coverage(self.to_current(patch.source()), r),
        }
    }
}

/// Fixed 90-degree rotation. 90 and 270 swap width and height; 180 keeps them.
fn rotate(w: u32, h: u32, src: &[u8], r: Rotate) -> (u32, u32, Vec<u8>) {
    let (wu, hu) = (w as usize, h as usize);
    let px = |x: usize, y: usize| {
        let i = (y * wu + x) * 4;
        [src[i], src[i + 1], src[i + 2], src[i + 3]]
    };
    match r {
        Rotate::None => (w, h, src.to_vec()),
        Rotate::Cw90 => {
            // New (w', h') = (h, w). dst(x', y') = src(y', h-1-x').
            let (nw, nh) = (h, w);
            let mut dst = vec![0u8; src.len()];
            for y in 0..nh as usize {
                for x in 0..nw as usize {
                    let p = px(y, hu - 1 - x);
                    let di = (y * nw as usize + x) * 4;
                    dst[di..di + 4].copy_from_slice(&p);
                }
            }
            (nw, nh, dst)
        }
        Rotate::Cw180 => {
            let mut dst = vec![0u8; src.len()];
            for y in 0..hu {
                for x in 0..wu {
                    let p = px(wu - 1 - x, hu - 1 - y);
                    let di = (y * wu + x) * 4;
                    dst[di..di + 4].copy_from_slice(&p);
                }
            }
            (w, h, dst)
        }
        Rotate::Cw270 => {
            // New (w', h') = (h, w). dst(x', y') = src(w-1-y', x').
            let (nw, nh) = (h, w);
            let mut dst = vec![0u8; src.len()];
            for y in 0..nh as usize {
                for x in 0..nw as usize {
                    let p = px(wu - 1 - y, x);
                    let di = (y * nw as usize + x) * 4;
                    dst[di..di + 4].copy_from_slice(&p);
                }
            }
            (nw, nh, dst)
        }
    }
}

/// Mirror a `w` by `h` buffer horizontally and/or vertically, exactly.
fn flip(w: u32, h: u32, src: &[u8], f: Flip) -> Vec<u8> {
    let (wu, hu) = (w as usize, h as usize);
    let mut dst = vec![0u8; src.len()];
    for y in 0..hu {
        let sy = if f.v { hu - 1 - y } else { y };
        for x in 0..wu {
            let sx = if f.h { wu - 1 - x } else { x };
            let (si, di) = ((sy * wu + sx) * 4, (y * wu + x) * 4);
            dst[di..di + 4].copy_from_slice(&src[si..si + 4]);
        }
    }
    dst
}

/// Crop to a normalised rectangle. The rectangle is mapped to integer pixel
/// bounds and clamped to at least one pixel in each axis so a render can never
/// produce an empty buffer.
fn crop(w: u32, h: u32, src: &[u8], rect: CropRect) -> (u32, u32, Vec<u8>) {
    let wu = w as usize;
    let (x0, y0, cw, ch) = crop_bounds(w, h, rect);

    let mut dst = vec![0u8; cw * ch * 4];
    for y in 0..ch {
        let src_row = ((y0 + y) * wu + x0) * 4;
        let dst_row = (y * cw) * 4;
        dst[dst_row..dst_row + cw * 4].copy_from_slice(&src[src_row..src_row + cw * 4]);
    }
    (cw as u32, ch as u32, dst)
}

/// The pixel origin and size [`crop`] keeps of a `w` by `h` image.
fn crop_bounds(w: u32, h: u32, rect: CropRect) -> (usize, usize, usize, usize) {
    let x0 = (rect.x * w as f32).round().clamp(0.0, (w - 1) as f32) as usize;
    let y0 = (rect.y * h as f32).round().clamp(0.0, (h - 1) as f32) as usize;
    let cw = ((rect.w * w as f32).round() as usize).clamp(1, w as usize - x0);
    let ch = ((rect.h * h as f32).round() as usize).clamp(1, h as usize - y0);
    (x0, y0, cw, ch)
}

/// The canvas [`straighten`] grows a `w` by `h` image to. With `parity` the
/// canvas keeps the input size.
fn straighten_size(w: u32, h: u32, sin: f64, cos: f64, parity: bool) -> (u32, u32) {
    if parity {
        return (w, h);
    }
    let (wf, hf) = (w as f64, h as f64);
    let nw = (wf * cos.abs() + hf * sin.abs()).ceil().max(1.0) as u32;
    let nh = (wf * sin.abs() + hf * cos.abs()).ceil().max(1.0) as u32;
    (nw, nh)
}

/// Straighten: rotate about the centre by `deg` degrees and grow the canvas to
/// the rotated bounding box, sampling bilinearly and filling exposed corners
/// with transparent pixels. Zero degrees is a no-op (the stack never stores it,
/// but guard anyway).
fn straighten(w: u32, h: u32, src: &[u8], deg: f32, parity: bool) -> (u32, u32, Vec<u8>) {
    if deg == 0.0 {
        return (w, h, src.to_vec());
    }
    let theta = (deg as f64).to_radians();
    let (sin, cos) = theta.sin_cos();
    let (wf, hf) = (w as f64, h as f64);

    // Bounding box of the rotated image.
    let (nw, nh) = straighten_size(w, h, sin, cos, parity);
    // The parity straighten zooms about the centre so the rotated photo fills
    // the unchanged frame, and clamps to the edge pixels to absorb rounding.
    let zoom = if parity {
        geometry::straighten_zoom(w, h, deg)
    } else {
        1.0
    };

    let (wu, hu) = (w as usize, h as usize);
    let src_cx = wf / 2.0;
    let src_cy = hf / 2.0;
    let dst_cx = nw as f64 / 2.0;
    let dst_cy = nh as f64 / 2.0;

    // Sample the source by rotating each destination pixel back by -theta.
    let sample = |fx: f64, fy: f64| -> [u8; 4] {
        let (fx, fy) = if parity {
            (
                fx.clamp(0.0, (wu - 1) as f64),
                fy.clamp(0.0, (hu - 1) as f64),
            )
        } else {
            (fx, fy)
        };
        if fx < 0.0 || fy < 0.0 || fx > (wu - 1) as f64 || fy > (hu - 1) as f64 {
            return [0, 0, 0, 0];
        }
        let x0 = fx.floor() as usize;
        let y0 = fy.floor() as usize;
        let x1 = (x0 + 1).min(wu - 1);
        let y1 = (y0 + 1).min(hu - 1);
        let dx = fx - x0 as f64;
        let dy = fy - y0 as f64;
        let at = |x: usize, y: usize| {
            let i = (y * wu + x) * 4;
            [
                src[i] as f64,
                src[i + 1] as f64,
                src[i + 2] as f64,
                src[i + 3] as f64,
            ]
        };
        let p00 = at(x0, y0);
        let p10 = at(x1, y0);
        let p01 = at(x0, y1);
        let p11 = at(x1, y1);
        let mut out = [0u8; 4];
        for c in 0..4 {
            let top = p00[c] * (1.0 - dx) + p10[c] * dx;
            let bot = p01[c] * (1.0 - dx) + p11[c] * dx;
            out[c] = (top * (1.0 - dy) + bot * dy).round().clamp(0.0, 255.0) as u8;
        }
        out
    };

    let mut dst = vec![0u8; nw as usize * nh as usize * 4];
    for y in 0..nh as usize {
        for x in 0..nw as usize {
            // Destination pixel centre relative to the destination centre.
            let rx = x as f64 + 0.5 - dst_cx;
            let ry = y as f64 + 0.5 - dst_cy;
            // Rotate back by -theta to find the source coordinate.
            let sx = (rx * cos + ry * sin) / zoom + src_cx - 0.5;
            let sy = (-rx * sin + ry * cos) / zoom + src_cy - 0.5;
            let p = sample(sx, sy);
            let di = (y * nw as usize + x) * 4;
            dst[di..di + 4].copy_from_slice(&p);
        }
    }
    (nw, nh, dst)
}

/// Exposure in stops: multiply the gamma-encoded byte values by `2^stops`, as a
/// preview approximation; alpha is untouched. Gamma-encoded sRGB, per channel,
/// no luma weighting; frozen for existing sidecar compatibility, not the
/// canonical colour model.
fn exposure(buf: &mut [u8], stops: f32) {
    let gain = 2f32.powf(stops);
    for px in buf.as_chunks_mut::<4>().0 {
        for c in px.iter_mut().take(3) {
            *c = (*c as f32 * gain).round().clamp(0.0, 255.0) as u8;
        }
    }
}

/// Contrast as a multiplier about the mid grey pivot (0.5), applied to
/// gamma-encoded bytes. Identity is 1.0. Gamma-encoded sRGB, per channel, no
/// luma weighting; frozen for existing sidecar compatibility, not the canonical
/// colour model.
fn contrast(buf: &mut [u8], mult: f32) {
    for px in buf.as_chunks_mut::<4>().0 {
        for c in px.iter_mut().take(3) {
            let v = *c as f32 / 255.0;
            let out = (v - 0.5) * mult + 0.5;
            *c = (out * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
}

/// White-balance temperature shift in `[-100, 100]`: negative cools (lifts
/// blue, drops red), positive warms (lifts red, drops blue). Green is the
/// anchor. Works on gamma-encoded bytes. The shift is scaled so the full range
/// moves a channel by up to ~30 levels, enough to see without clipping a
/// neutral grey. Gamma-encoded sRGB, per channel, no luma weighting; frozen for
/// existing sidecar compatibility, not the canonical colour model.
fn white_balance(buf: &mut [u8], shift: f32) {
    let delta = shift * 0.3; // +-100 -> +-30 levels
    for px in buf.as_chunks_mut::<4>().0 {
        let r = px[0] as f32 + delta;
        let b = px[2] as f32 - delta;
        px[0] = r.round().clamp(0.0, 255.0) as u8;
        px[2] = b.round().clamp(0.0, 255.0) as u8;
    }
}

/// Saturation as a multiplier about the pixel's luma. 0 is greyscale, 1 is
/// identity, 2 is doubled chroma. Uses Rec.601 luma weights on gamma-encoded
/// bytes. Gamma-encoded sRGB with Rec.601 luma; frozen for existing sidecar
/// compatibility, not the canonical colour model.
fn saturation(buf: &mut [u8], mult: f32) {
    for px in buf.as_chunks_mut::<4>().0 {
        let r = px[0] as f32;
        let g = px[1] as f32;
        let b = px[2] as f32;
        let luma = 0.299 * r + 0.587 * g + 0.114 * b;
        px[0] = (luma + (r - luma) * mult).round().clamp(0.0, 255.0) as u8;
        px[1] = (luma + (g - luma) * mult).round().clamp(0.0, 255.0) as u8;
        px[2] = (luma + (b - luma) * mult).round().clamp(0.0, 255.0) as u8;
    }
}

/// The output of [`render`], tagged by the pipeline that produced it.
#[derive(Debug, Clone, PartialEq)]
pub enum Rendered {
    /// A render v1 result: dimensions and an sRGB RGBA8 buffer, exactly what
    /// [`apply`] returns.
    Byte {
        /// Output width in pixels.
        width: u32,
        /// Output height in pixels.
        height: u32,
        /// Output sRGB RGBA8 pixels.
        rgba: Vec<u8>,
    },
    /// A render v2 result in linear Rec.709 float, not yet clipped or encoded.
    Float(LinearImage),
}

/// Render a versioned record onto an sRGB RGBA8 source.
///
/// The dispatch rule: the render version comes only from the record, which the
/// sidecar reader set from the stored keys. A [`StackRecord::V1`] always goes to
/// the frozen byte kernels through [`apply`]. A [`StackRecord::V2`] always goes
/// to the float kernels in the same canonical operation order. The version is
/// never inferred from which ops are present.
///
/// `source_id` combines with the stack's grain seed in both render versions.
pub fn render(
    record: &StackRecord,
    width: u32,
    height: u32,
    rgba: &[u8],
    source_id: u64,
) -> Result<Rendered> {
    match record {
        StackRecord::V1(stack) => {
            let (width, height, rgba) = apply(stack, width, height, rgba, source_id);
            Ok(Rendered::Byte {
                width,
                height,
                rgba,
            })
        }
        StackRecord::V2(stack) => render_float(&stack.ops(), width, height, rgba, source_id),
        StackRecord::V3(stack) => render_float_v3(
            &stack.ops(),
            width,
            height,
            rgba,
            source_id,
            matches!(
                stack.render_version(),
                RenderVersion::V5 | RenderVersion::V6
            ),
        ),
    }
}

fn render_float_v3(
    ops: &[Op],
    width: u32,
    height: u32,
    rgba: &[u8],
    source_id: u64,
    parity: bool,
) -> Result<Rendered> {
    if ops.iter().any(|op| matches!(op, Op::Retouch(_))) {
        return Err(EditError::NotInRenderVersion {
            op: OpKind::Retouch.key(),
            version: if parity {
                RenderVersion::V5
            } else {
                RenderVersion::V3
            }
            .as_u32(),
        });
    }
    ensure_float_kernels(
        ops.iter()
            .map(|op| (op.kind().key(), float_kernel_available(op))),
    )?;
    let image = LinearImage::from_srgb8(width, height, rgba)?;
    let ordered = final_crop_ops(ops);
    let out = render_float_ops(&ordered, image, source_id, parity)?;
    Ok(Rendered::Float(out))
}

/// The render v2 pipeline. Decode once, carry linear float through every
/// operation, and leave output encoding to the caller.
fn ensure_float_kernels(support: impl IntoIterator<Item = (&'static str, bool)>) -> Result<()> {
    if let Some((op, _)) = support.into_iter().find(|(_, available)| !available) {
        return Err(EditError::NotInRenderVersion {
            op,
            version: RenderVersion::V2.as_u32(),
        });
    }
    Ok(())
}

fn float_kernel_available(op: &Op) -> bool {
    float_kernel_for(op.kind())
}

/// Whether the float renderer has a kernel for `kind`. The match is
/// exhaustive, so a new op kind must answer here before it compiles.
pub fn float_kernel_for(kind: OpKind) -> bool {
    match kind {
        OpKind::Rotate
        | OpKind::Flip
        | OpKind::Crop
        | OpKind::Straighten
        | OpKind::RedEye
        | OpKind::Retouch
        | OpKind::Levels
        | OpKind::Exposure
        | OpKind::Contrast
        | OpKind::FillLight
        | OpKind::Highlights
        | OpKind::Shadows
        | OpKind::WhiteBalance
        | OpKind::ColorTemperature
        | OpKind::NeutralBalance
        | OpKind::Saturation
        | OpKind::Sharpen
        | OpKind::FilteredBw
        | OpKind::FocalBw
        | OpKind::GraduatedTint
        | OpKind::Sepia
        | OpKind::Warmify
        | OpKind::Tint
        | OpKind::Invert
        | OpKind::Posterize
        | OpKind::Pixelate
        | OpKind::Vignette
        | OpKind::SoftFocus
        | OpKind::Glow
        | OpKind::FilmGrain
        | OpKind::Border
        | OpKind::Polaroid
        | OpKind::DropShadow
        | OpKind::MuseumMatte
        | OpKind::Cinemascope
        | OpKind::Infrared
        | OpKind::HeatMap
        | OpKind::DuoTone
        | OpKind::PencilSketch
        | OpKind::Neon
        | OpKind::ComicBook
        | OpKind::Lomo
        | OpKind::Holga
        | OpKind::Hdr
        | OpKind::Orton
        | OpKind::Sixties
        | OpKind::CrossProcess
        | OpKind::Boost
        | OpKind::Soften
        | OpKind::FocalZoom
        | OpKind::Text => true,
    }
}

/// WI-14a: whether a record of `version` can hold and render a non-identity
/// op of `kind`. The UI asks this per control in place of a version test.
///
/// - Version 1 holds every op: the frozen kernels draw them all.
/// - Version 2 holds an op when the float renderer has its kernel.
/// - Version 3 holds the same, less Retouch: `FinalCropStack` refuses a
///   non-identity Retouch (`refuse_retouch_in_v3`), because `FrameMap` maps
///   patches in the version 1 and 2 geometry order only.
pub fn op_capable(version: RenderVersion, kind: OpKind) -> bool {
    match version {
        RenderVersion::V1 | RenderVersion::V4 => true,
        RenderVersion::V2 => float_kernel_for(kind),
        RenderVersion::V3 | RenderVersion::V5 | RenderVersion::V6 => {
            float_kernel_for(kind) && kind != OpKind::Retouch
        }
    }
}

fn render_float(
    ops: &[Op],
    width: u32,
    height: u32,
    rgba: &[u8],
    source_id: u64,
) -> Result<Rendered> {
    ensure_float_kernels(
        ops.iter()
            .map(|op| (op.kind().key(), float_kernel_available(op))),
    )?;
    let image = LinearImage::from_srgb8(width, height, rgba)?;
    let out = render_float_ops(ops, image, source_id, false)?;
    Ok(Rendered::Float(out))
}

/// Render a version 2 or 3 [`StackRecord`] directly over an existing
/// [`LinearImage`]. Version 3 runs in final-crop order and refuses Retouch, as
/// [`render`] does. Refuses a version 1 record with
/// [`EditError::WrongRenderVersion`].
///
/// Diagnostic only: the kernels' scratch is allocated outside the governor.
/// Tests and oracles use it; production work goes through
/// [`crate::execute_plan`].
pub fn render_linear_diagnostic(
    record: &StackRecord,
    image: LinearImage,
    source_id: u64,
) -> Result<LinearImage> {
    let ops = planned_float_ops(record)?;
    render_float_ops(&ops, image, source_id, uses_parity_kernels(record))
}

/// Whether the float path renders `record` with the Picasa-parity kernels
/// (render version 5). Version 4 is a byte record and never reaches it.
fn uses_parity_kernels(record: &StackRecord) -> bool {
    matches!(
        record.render_version(),
        RenderVersion::V5 | RenderVersion::V6
    )
}

fn render_float_ops(
    ops: &[Op],
    mut image: LinearImage,
    source_id: u64,
    parity: bool,
) -> Result<LinearImage> {
    let frame = FrameMap::from_ops(ops, image.width(), image.height(), parity);
    for op in ops {
        image = apply_float_op(op, image, &frame, source_id, parity)?;
    }
    Ok(image)
}

/// One contiguous float operation. Geometry returns a new frame; every other
/// operation changes `image` in place and returns it.
fn apply_float_op(
    op: &Op,
    mut image: LinearImage,
    frame: &FrameMap,
    source_id: u64,
    parity: bool,
) -> Result<LinearImage> {
    match op {
        Op::Rotate(turn) => {
            let turn = match turn {
                Rotate::None => return Ok(image),
                Rotate::Cw90 => geometry::QuarterTurn::Cw90,
                Rotate::Cw180 => geometry::QuarterTurn::Cw180,
                Rotate::Cw270 => geometry::QuarterTurn::Cw270,
            };
            image = geometry::rotate(&image, turn);
        }
        Op::Flip(f) => image = geometry::flip(&image, f.h, f.v),
        Op::Crop(rect) => {
            let (x, y, w, h) = crop_bounds(image.width(), image.height(), *rect);
            image = geometry::crop(&image, x as u32, y as u32, w as u32, h as u32)?;
        }
        Op::Straighten(deg) => image = geometry::straighten_with(&image, *deg, parity)?,
        Op::RedEye(r) if parity => effects::red_eye_parity(&mut image, r.strength(), r.regions())?,
        Op::RedEye(r) => effects::red_eye(&mut image, r.strength(), r.regions())?,
        Op::Retouch(r) => {
            debug_assert_eq!(frame.current_size(), (image.width(), image.height()));
            for patch in r.patches() {
                if frame.status(patch).heals() {
                    let kernel = if r.adapts() {
                        composite::retouch_patch_adapted
                    } else {
                        composite::retouch_patch
                    };
                    kernel(
                        &mut image,
                        frame.to_current(patch.target()),
                        frame.to_current(patch.source()),
                        frame.radius_px(patch.radius()),
                        patch.feather(),
                        patch.opacity(),
                    )?;
                }
            }
        }
        Op::Levels(l) => tone::levels(&mut image, l.black(), l.white())?,
        Op::Exposure(stops) => tone::exposure(&mut image, *stops)?,
        Op::Contrast(mult) => tone::contrast(&mut image, *mult)?,
        Op::FillLight(amount) if parity => tone::fill_light_parity(&mut image, *amount)?,
        Op::FillLight(amount) => tone::fill_light(&mut image, *amount)?,
        Op::Highlights(amount) if parity => tone::highlights_parity(&mut image, *amount)?,
        Op::Highlights(amount) => tone::highlights(&mut image, *amount)?,
        Op::Shadows(amount) if parity => tone::shadows_parity(&mut image, *amount)?,
        Op::Shadows(amount) => tone::shadows(&mut image, *amount)?,
        Op::WhiteBalance(shift) => tone::white_balance(&mut image, *shift)?,
        Op::ColorTemperature(amount) if parity => {
            tone::color_temperature_parity(&mut image, *amount)?;
        }
        Op::ColorTemperature(amount) => tone::color_temperature(&mut image, *amount)?,
        Op::NeutralBalance(balance) if parity => {
            tone::neutral_balance_parity(&mut image, *balance)?;
        }
        Op::NeutralBalance(balance) => tone::neutral_balance(&mut image, *balance)?,
        Op::Saturation(mult) => tone::saturation(&mut image, *mult)?,
        Op::Sharpen(amount) => effects::sharpen(&mut image, *amount)?,
        Op::FilteredBw(f) => effects::filtered_bw(&mut image, f.color(), f.amount())?,
        Op::FocalBw(f) => {
            effects::focal_bw(&mut image, f.amount(), f.size(), f.sharpness(), f.centre())?;
        }
        Op::GraduatedTint(g) => effects::graduated_tint(
            &mut image,
            g.color(),
            g.amount(),
            g.shade(),
            g.feather(),
            g.split(),
        )?,
        Op::Sepia(amount) if parity => effects::sepia_parity(&mut image, *amount)?,
        Op::Sepia(amount) => effects::sepia(&mut image, *amount)?,
        Op::Warmify(amount) => effects::warmify(&mut image, *amount)?,
        Op::Invert(amount) => effects::invert(&mut image, *amount)?,
        Op::Posterize(levels) => effects::posterize(&mut image, *levels)?,
        Op::Pixelate(fraction) => effects::pixelate(&mut image, *fraction)?,
        Op::Vignette(v) => effects::vignette(&mut image, v.amount(), v.size(), v.color())?,
        Op::Infrared(amount) => effects::infrared(&mut image, *amount)?,
        Op::HeatMap(amount) => effects::heat_map(&mut image, *amount)?,
        Op::DuoTone(amount) => effects::duo_tone(&mut image, *amount)?,
        Op::PencilSketch(amount) => effects::pencil_sketch(&mut image, *amount)?,
        Op::Neon(amount) => effects::neon(&mut image, *amount)?,
        Op::ComicBook(amount) => effects::comic_book(&mut image, *amount)?,
        Op::Boost(amount) => {
            effects::local_look(&mut image, fotella_image::LocalLook::Boost, *amount)?;
        }
        Op::CrossProcess(amount) => {
            effects::local_look(&mut image, fotella_image::LocalLook::CrossProcess, *amount)?;
        }
        Op::Sixties(amount) => {
            effects::local_look(&mut image, fotella_image::LocalLook::Sixties, *amount)?;
        }
        Op::Lomo(amount) => effects::lomo(&mut image, *amount)?,
        Op::Soften(_) | Op::Orton(_) | Op::Hdr(_) | Op::Holga(_) => {
            if let Some((look, amount)) = blur_look_of(op) {
                effects::blur_look(&mut image, look, amount)?;
            }
        }
        Op::FocalZoom(amount) => effects::focal_zoom(&mut image, *amount)?,
        Op::Border(_)
        | Op::Polaroid(_)
        | Op::DropShadow(_)
        | Op::MuseumMatte(_)
        | Op::Cinemascope(_) => {
            if let Some(layout) = op.frame_layout(image.width(), image.height()) {
                effects::frame(&mut image, &layout)?;
            }
        }
        Op::Tint(t) if parity => effects::tint_parity(&mut image, t.color(), t.amount())?,
        Op::Tint(t) => effects::tint(&mut image, t.color(), t.amount())?,
        Op::SoftFocus(s) if parity => {
            effects::soft_focus_parity(
                &mut image,
                s.amount(),
                s.size(),
                s.sharpness(),
                s.centre(),
            )?;
        }
        Op::SoftFocus(s) => {
            effects::soft_focus(&mut image, s.amount(), s.size(), s.sharpness(), s.centre())?;
        }
        Op::Glow(g) => effects::glow(&mut image, g.intensity(), g.radius())?,
        Op::FilmGrain(g) if parity => {
            effects::film_grain_parity(&mut image, g.amount(), g.seed(), source_id)?;
        }
        Op::FilmGrain(g) => {
            effects::film_grain(&mut image, g.amount(), g.seed(), source_id)?;
        }
        Op::Text(text) => crate::text::render_text_float(&mut image, text),
    }
    Ok(image)
}

/// Size of the frame after `op` on a `w` by `h` frame.
fn op_output_size(op: &Op, w: u32, h: u32, parity: bool) -> (u32, u32) {
    match op {
        Op::Rotate(Rotate::Cw90 | Rotate::Cw270) => (h, w),
        Op::Crop(rect) => {
            let (_, _, cw, ch) = crop_bounds(w, h, *rect);
            (cw as u32, ch as u32)
        }
        Op::Straighten(deg) => geometry::straighten_size_with(w, h, *deg, parity),
        _ => (w, h),
    }
}

/// Whether `op` writes a new frame rather than changing its input in place.
fn is_new_frame(op: &Op) -> bool {
    matches!(
        op,
        Op::Rotate(Rotate::Cw90 | Rotate::Cw180 | Rotate::Cw270)
            | Op::Flip(_)
            | Op::Crop(_)
            | Op::Straighten(_)
    )
}

/// Frozen source bytes of every healing patch of `r` on the current frame.
fn retouch_frozen_bytes<'a>(
    r: &'a crate::op::RetouchStack,
    frame: &'a FrameMap,
    w: u32,
    h: u32,
) -> impl Iterator<Item = Option<u64>> + 'a {
    r.patches()
        .iter()
        .filter(|patch| frame.status(patch).heals())
        .map(move |patch| {
            fotella_image::tiled::retouch_frozen_size(
                w,
                h,
                frame.to_current(patch.target()),
                frame.to_current(patch.source()),
                frame.radius_px(patch.radius()),
                patch.opacity(),
            )
            .map(|(fw, fh)| (fw as u64) * (fh as u64) * 16)
        })
}

/// The blur look and amount of a blurred-blend op, or `None` for any other.
fn blur_look_of(op: &Op) -> Option<(fotella_image::BlurLook, f32)> {
    use fotella_image::BlurLook;
    match *op {
        Op::Soften(v) => Some((BlurLook::Soften, v)),
        Op::Orton(v) => Some((BlurLook::Orton, v)),
        Op::Hdr(v) => Some((BlurLook::Hdr, v)),
        Op::Holga(v) => Some((BlurLook::Holga, v)),
        _ => None,
    }
}

/// Bytes a contiguous operation allocates beyond its input frame, read from
/// the kernels: the new frame for geometry (a clone at zero degrees of
/// straighten), `[f64; 3]` source and horizontal planes for sharpen (48 B/px),
/// an RGB plane, its blurred copy and the box scratch for soft focus and glow
/// (36 B/px), the frozen source box for retouch, and the text masks.
fn contiguous_op_extra(op: &Op, w: u32, h: u32, frame: &FrameMap) -> u64 {
    let px = u64::from(w) * u64::from(h);
    match op {
        Op::Rotate(Rotate::None) => 0,
        Op::Flip(f) if *f == Flip::NONE => 0,
        _ if is_new_frame(op) => {
            let (ow, oh) = op_output_size(op, w, h, frame.parity);
            fotella_image::tiled::linear_bytes(ow, oh)
        }
        Op::Sharpen(amount) if *amount != 0.0 => 48 * px,
        Op::SoftFocus(s) if s.amount() != 0.0 => 36 * px,
        Op::Glow(g) if g.intensity() != 0.0 => 36 * px,
        // Pencil Sketch: the RGB plane, the inverse plane and the box scratch.
        Op::PencilSketch(v) if *v != 0.0 => 36 * px,
        // Neon and Comic Book: the RGB plane, the luma plane and the field.
        Op::Neon(v) | Op::ComicBook(v) if *v != 0.0 => 20 * px,
        // The blurred-blend looks: the RGB plane, its blurred copy and the box
        // scratch. Focal Zoom: the RGB plane and the zoomed plane.
        Op::Soften(v) | Op::Orton(v) | Op::Hdr(v) | Op::Holga(v) if *v != 0.0 => 36 * px,
        Op::FocalZoom(v) if *v != 0.0 => 24 * px,
        // The frames that scale the photo copy the frame (16 bytes a pixel).
        Op::Polaroid(_) | Op::DropShadow(_) | Op::MuseumMatte(_) => 16 * px,
        Op::Retouch(r) => retouch_frozen_bytes(r, frame, w, h)
            .map(|b| b.unwrap_or(0))
            .max()
            .unwrap_or(0),
        Op::Text(text) => crate::text::text_mask_bytes(w, h, text).map_or(0, |(b, k)| b.max(k)),
        _ => 0,
    }
}

/// [`render_float_ops`] with every allocation leased first: the new frame of
/// a geometry operation, each kernel's scratch, each retouch patch's frozen
/// box, and the text masks. The pixels are the same as the unleased loop.
///
/// Every operation is one node in `nodes`. In a preview, a run of consecutive
/// operations that have GPU kernels goes to the accelerator as one upload,
/// one dispatch per kernel and one readback, when the request and the cost
/// model choose it; each of those nodes is recorded as GPU only after the
/// accelerator returned its result. A node the CPU ran under a GPU or
/// Automatic request carries the reason.
#[allow(clippy::too_many_arguments)]
fn render_contiguous_governed(
    ops: &[Op],
    image: fotella_image::tiled::LeasedImage,
    source_id: u64,
    parity: bool,
    governor: &fotella_core::MemoryGovernor,
    backends: &Backends<'_>,
    stage: NodeStage,
    nodes: &mut BackendRecord,
) -> Result<fotella_image::tiled::LeasedImage> {
    let frame = FrameMap::from_ops(ops, image.image().width(), image.image().height(), parity);
    let (mut image, mut lease) = image.into_parts();
    // A reason for the CPU, and how many of the next nodes it covers.
    let mut pending: Option<(String, usize)> = None;
    let mut i = 0;
    while i < ops.len() {
        let op = &ops[i];
        let (w, h) = (image.width(), image.height());
        if pending.is_none()
            && stage == NodeStage::Preview
            && backends.request != ComputeBackend::Cpu
        {
            let run = ops[i..]
                .iter()
                .take_while(|op| !op.is_identity() && pixel_kernel(op).is_some())
                .count();
            if run > 0 {
                let choice = match backends.gpu {
                    Err(why) => Err(format!("no GPU accelerator: {why}")),
                    Ok(gpu) => {
                        let prediction = backends.cost.predict(u64::from(w) * u64::from(h), run);
                        if backends.request == ComputeBackend::Auto && !prediction.gpu_wins() {
                            Err(format!(
                                "Automatic chose the CPU: {} (cost model measured on {})",
                                prediction.words(),
                                backends.cost.measured_on
                            ))
                        } else {
                            let kernels: Vec<_> =
                                ops[i..i + run].iter().filter_map(pixel_kernel).collect();
                            gpu.run(&mut image, &kernels, governor)
                                .map_err(|e| format!("the GPU run failed, so the CPU ran it: {e}"))
                        }
                    }
                };
                match choice {
                    Ok(done) => {
                        let first = ops[i..i + run]
                            .first()
                            .map(|op| decl(op, w, h, true).name)
                            .unwrap_or_default();
                        for (j, op) in ops[i..i + run].iter().enumerate() {
                            let mut node = ExecutedNode::new(
                                decl(op, w, h, true),
                                stage,
                                backends.request,
                                Ran::Gpu,
                            );
                            node.gpu = Some(if j == 0 {
                                GpuMemory {
                                    requested_bytes: done.requested_bytes,
                                    padding_estimate_bytes: done.padding_estimate_bytes,
                                }
                            } else {
                                node.detail = format!(" (in the {first} GPU run)");
                                GpuMemory::default()
                            });
                            nodes.push(node);
                        }
                        i += run;
                        continue;
                    }
                    Err(reason) => pending = Some((reason, run)),
                }
            }
        }
        let reason = match pending.take() {
            Some((reason, left)) => {
                if left > 1 {
                    pending = Some((reason.clone(), left - 1));
                }
                Some(reason)
            }
            None if op.is_identity() && pixel_kernel(op).is_some() => {
                Some(IDENTITY_RUNS_NOTHING.to_string())
            }
            None => None,
        };
        let node = cpu_node(decl(op, w, h, true), stage, backends.request, reason);
        i += 1;
        match op {
            Op::Text(text) => {
                crate::text::render_text_float_governed(&mut image, text, governor)?;
            }
            Op::Retouch(r) => {
                for patch in r.patches() {
                    if !frame.status(patch).heals() {
                        continue;
                    }
                    let (target, source) = (
                        frame.to_current(patch.target()),
                        frame.to_current(patch.source()),
                    );
                    let radius = frame.radius_px(patch.radius());
                    let frozen = fotella_image::tiled::retouch_frozen_size(
                        w,
                        h,
                        target,
                        source,
                        radius,
                        patch.opacity(),
                    )
                    .map_or(0, |(fw, fh)| (fw as u64) * (fh as u64) * 16);
                    let _frozen =
                        governor.try_acquire(fotella_core::MemoryKind::CpuScratch, frozen)?;
                    let kernel = if r.adapts() {
                        composite::retouch_patch_adapted
                    } else {
                        composite::retouch_patch
                    };
                    kernel(
                        &mut image,
                        target,
                        source,
                        radius,
                        patch.feather(),
                        patch.opacity(),
                    )?;
                }
            }
            _ if is_new_frame(op) => {
                let next = governor.try_acquire(
                    fotella_core::MemoryKind::CpuPixels,
                    contiguous_op_extra(op, w, h, &frame),
                )?;
                image = apply_float_op(op, image, &frame, source_id, parity)?;
                lease = next;
            }
            _ => {
                let _scratch = governor.try_acquire(
                    fotella_core::MemoryKind::CpuScratch,
                    contiguous_op_extra(op, w, h, &frame),
                )?;
                image = apply_float_op(op, image, &frame, source_id, parity)?;
            }
        }
        nodes.push(node);
    }
    Ok(fotella_image::tiled::LeasedImage::new(image, lease))
}

/// Tile edge used to fill a contiguous frame or a proxy from a tile source.
pub(crate) const SOURCE_READ_EDGE: u32 = 256;

/// The export a plan must leave room for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExportShape {
    /// Encoded format.
    pub format: fotella_export::ExportFormat,
    /// Bytes the export's metadata lease takes: the metadata read, the
    /// writer's copies and the output profile
    /// ([`fotella_export::metadata_lease_bytes`]).
    pub metadata_bytes: u64,
}

/// A version 2 job to plan: the stack, where its pixels come from, and what
/// it must produce.
pub struct FloatWork<'a> {
    /// The record to render. A version 1 record is refused.
    pub record: &'a StackRecord,
    /// The source frame, read through its tiles.
    pub source: &'a dyn fotella_image::tiled::TileSource,
    /// Bytes the source holds under a lease for the whole job.
    pub retained_bytes: u64,
    /// Interactive preview rather than a saved result.
    pub interactive: bool,
    /// The full-resolution export the job ends in, if any.
    pub export: Option<ExportShape>,
    /// Free bytes on the temporary-file filesystem.
    pub available_temporary_bytes: u64,
}

/// The job's cost on every path, derived from the leases each pass takes.
struct FloatCost<'a> {
    ops: Vec<Op>,
    width: u32,
    height: u32,
    source: &'a dyn fotella_image::tiled::TileSource,
    export: Option<ExportShape>,
    /// Whether the record renders with the parity kernels and geometry.
    parity: bool,
}

fn overflow(context: &'static str) -> fotella_core::MemoryError {
    fotella_core::MemoryError::ArithmeticOverflow { context }
}

impl FloatCost<'_> {
    fn source_scratch(&self, edge: u32) -> std::result::Result<u64, fotella_core::MemoryError> {
        self.source
            .scratch_bytes(edge)
            .map_err(|_| overflow("source scratch bytes"))
    }

    fn export_stage(&self, width: u32) -> u64 {
        self.export.map_or(0, |e| {
            e.metadata_bytes + fotella_export::stream_scratch_bytes(e.format, width)
        })
    }

    /// Peak of the contiguous kernels over a `w` by `h` start.
    fn contiguous_ops_peak(&self, w: u32, h: u32) -> (u64, u32, u32) {
        let frame = FrameMap::from_ops(&self.ops, w, h, self.parity);
        let (mut w, mut h) = (w, h);
        let mut peak = 0;
        for op in &self.ops {
            peak = peak.max(
                fotella_image::tiled::linear_bytes(w, h) + contiguous_op_extra(op, w, h, &frame),
            );
            (w, h) = op_output_size(op, w, h, self.parity);
        }
        (peak, w, h)
    }

    /// The tiled job on edge `edge`: its largest halo, its peak-live leases
    /// and the most spill bytes alive at once.
    fn tiled_schedule(
        &self,
        edge: u32,
    ) -> std::result::Result<(u32, u64, u64), fotella_core::MemoryError> {
        use fotella_image::tiled::schedule;
        let tile = fotella_image::tiled::tile_bytes(edge);
        let frame_bytes = |w: u32, h: u32| {
            u64::from(w.div_ceil(edge))
                .checked_mul(u64::from(h.div_ceil(edge)))
                .and_then(|tiles| tiles.checked_mul(tile))
                .ok_or(overflow("tiled spill bytes"))
        };
        let frame = FrameMap::from_ops(&self.ops, self.width, self.height, self.parity);
        let (mut w, mut h) = (self.width, self.height);
        // Building the source frame: its scratch and the output tile.
        let mut peak = self.source_scratch(edge)? + tile;
        let mut spill = frame_bytes(w, h)?;
        let mut halo = 1u32;
        for op in &self.ops {
            let input = frame_bytes(w, h)?;
            let (ow, oh) = op_output_size(op, w, h, self.parity);
            let (adds, live) = match op {
                Op::Rotate(Rotate::None) => (0, input),
                Op::Flip(f) if *f == Flip::NONE => (0, input),
                Op::Rotate(_) | Op::Flip(_) | Op::Crop(_) => {
                    (schedule::rotate_or_crop(edge), input + frame_bytes(ow, oh)?)
                }
                Op::Straighten(deg) => (
                    schedule::straighten(edge, *deg),
                    input + frame_bytes(ow, oh)?,
                ),
                Op::Sharpen(amount) => (schedule::sharpen(edge, *amount), 2 * input),
                // The parity soft focus reads whole tiles into a
                // half-resolution plane and blends in place: no halo.
                Op::SoftFocus(s) if self.parity => {
                    (schedule::soft_focus_parity(edge, s.amount(), w, h), input)
                }
                Op::SoftFocus(s) => {
                    if s.amount() != 0.0 {
                        halo = halo.max(schedule::soft_focus_radius(w, h));
                    }
                    (schedule::soft_focus(edge, s.amount(), w, h), 3 * input)
                }
                Op::Glow(g) => {
                    if g.intensity() != 0.0 {
                        halo = halo.max(schedule::glow_radius(g.radius(), w, h));
                    }
                    (
                        schedule::glow(edge, g.intensity(), g.radius(), w, h),
                        4 * input,
                    )
                }
                Op::FocalBw(f) => (
                    if f.amount() == 0.0 {
                        0
                    } else {
                        schedule::in_place(edge)
                    },
                    input,
                ),
                Op::GraduatedTint(g) => (
                    if g.amount() == 0.0 {
                        0
                    } else {
                        schedule::in_place(edge)
                    },
                    input,
                ),
                Op::FilmGrain(g) => (
                    if g.amount() == 0.0 {
                        0
                    } else {
                        schedule::in_place(edge)
                    },
                    input,
                ),
                Op::Vignette(v) => (
                    if v.amount() == 0.0 {
                        0
                    } else {
                        schedule::in_place(edge)
                    },
                    input,
                ),
                Op::Border(_) | Op::Cinemascope(_) => (schedule::in_place(edge), input),
                Op::Polaroid(_) | Op::DropShadow(_) | Op::MuseumMatte(_) => {
                    let side = op
                        .frame_layout(w, h)
                        .map_or(0, |layout| layout.window_side(edge));
                    (schedule::frame_resample(edge, side), 2 * input)
                }
                Op::Pixelate(fraction) => {
                    let block = fotella_image::pixelate_block(*fraction, w, h);
                    if *fraction != 0.0 && block > 1 {
                        halo = halo.max(block);
                    }
                    (schedule::pixelate(edge, *fraction, w, h), 2 * input)
                }
                Op::PencilSketch(v) => {
                    if *v != 0.0 {
                        halo = halo.max(fotella_image::sketch_radius(w, h));
                    }
                    (schedule::pencil_sketch(edge, *v, w, h), 4 * input)
                }
                Op::Neon(v) | Op::ComicBook(v) => (schedule::sobel_style(edge, *v), 2 * input),
                Op::Infrared(_)
                | Op::HeatMap(_)
                | Op::DuoTone(_)
                | Op::Boost(_)
                | Op::CrossProcess(_)
                | Op::Sixties(_)
                | Op::Lomo(_) => (schedule::pixel_local(edge, h), input),
                Op::Soften(_) | Op::Orton(_) | Op::Hdr(_) | Op::Holga(_) => {
                    let (look, amount) =
                        blur_look_of(op).unwrap_or((fotella_image::BlurLook::Soften, 0.0));
                    let radius = look.radius(w, h);
                    if amount != 0.0 {
                        halo = halo.max(radius);
                    }
                    let prepared = look.blurs_encoded();
                    (
                        schedule::blur_look(edge, amount, radius, prepared),
                        if prepared { 4 * input } else { 3 * input },
                    )
                }
                Op::FocalZoom(v) => {
                    halo = halo.max(fotella_image::zoom_reach(w, h, *v));
                    (schedule::focal_zoom(edge, *v, w, h), 2 * input)
                }
                Op::RedEye(r) => {
                    let idle = r.strength() == 0.0 || r.regions().is_empty();
                    (if idle { 0 } else { schedule::in_place(edge) }, input)
                }
                Op::Retouch(r) => (
                    retouch_frozen_bytes(r, &frame, w, h)
                        .map(|frozen| schedule::retouch_patch(edge, frozen))
                        .max()
                        .unwrap_or(0),
                    input,
                ),
                Op::Text(text) => (
                    schedule::text(edge, crate::text::text_mask_bytes(w, h, text)),
                    input,
                ),
                Op::Levels(_)
                | Op::Exposure(_)
                | Op::Contrast(_)
                | Op::FillLight(_)
                | Op::Highlights(_)
                | Op::Shadows(_)
                | Op::WhiteBalance(_)
                | Op::ColorTemperature(_)
                | Op::NeutralBalance(_)
                | Op::Saturation(_)
                | Op::FilteredBw(_)
                | Op::Sepia(_)
                | Op::Warmify(_)
                | Op::Invert(_)
                | Op::Posterize(_)
                | Op::Tint(_) => (schedule::pixel_local(edge, h), input),
            };
            // The input frame's one-tile lease is alive through every pass.
            peak = peak.max(tile + adds);
            spill = spill.max(live);
            (w, h) = (ow, oh);
        }
        if self.export.is_some() {
            peak = peak.max(tile + self.export_stage(w));
        }
        Ok((halo, peak, spill))
    }
}

impl fotella_core::WorkCost for FloatCost<'_> {
    fn contiguous_peak(&self) -> std::result::Result<u64, fotella_core::MemoryError> {
        let build = fotella_image::tiled::schedule::linear_build(
            SOURCE_READ_EDGE,
            self.width,
            self.height,
            self.source_scratch(SOURCE_READ_EDGE)?,
        );
        let (ops, w, h) = self.contiguous_ops_peak(self.width, self.height);
        let export = if self.export.is_some() {
            fotella_image::tiled::linear_bytes(w, h) + self.export_stage(w)
        } else {
            0
        };
        Ok(build.max(ops).max(export))
    }

    fn proxy_peak(
        &self,
        width: u32,
        height: u32,
    ) -> std::result::Result<u64, fotella_core::MemoryError> {
        let build = fotella_image::tiled::schedule::proxy_build(
            SOURCE_READ_EDGE,
            width,
            height,
            self.source_scratch(SOURCE_READ_EDGE)?,
        );
        let (ops, _, _) = self.contiguous_ops_peak(width, height);
        Ok(build.max(ops))
    }

    fn tiled(
        &self,
        edge: u32,
    ) -> std::result::Result<Option<fotella_core::TiledCost>, fotella_core::MemoryError> {
        let (halo, peak_bytes, temporary_bytes) = self.tiled_schedule(edge)?;
        if halo >= edge {
            return Ok(None);
        }
        Ok(Some(fotella_core::TiledCost {
            halo,
            peak_bytes,
            temporary_bytes,
        }))
    }
}

fn final_crop_ops(ops: &[Op]) -> Vec<Op> {
    let mut ordered = Vec::with_capacity(ops.len());
    for kind in [
        OpKind::Rotate,
        OpKind::Flip,
        OpKind::Straighten,
        OpKind::Crop,
    ] {
        ordered.extend(ops.iter().filter(|op| op.kind() == kind).cloned());
    }
    ordered.extend(
        ops.iter()
            .filter(|op| {
                !matches!(
                    op.kind(),
                    OpKind::Rotate | OpKind::Flip | OpKind::Straighten | OpKind::Crop
                )
            })
            .cloned(),
    );
    ordered
}

fn planned_float_ops(record: &StackRecord) -> Result<Vec<Op>> {
    let ops = match record {
        StackRecord::V2(stack) => stack.ops(),
        StackRecord::V3(stack) => {
            let ops = stack.ops();
            if ops.iter().any(|op| matches!(op, Op::Retouch(_))) {
                return Err(EditError::NotInRenderVersion {
                    op: OpKind::Retouch.key(),
                    version: RenderVersion::V3.as_u32(),
                });
            }
            final_crop_ops(&ops)
        }
        StackRecord::V1(_) => {
            return Err(EditError::WrongRenderVersion {
                expected: RenderVersion::V2.as_u32(),
                found: record.render_version().as_u32(),
            });
        }
    };
    ensure_float_kernels(
        ops.iter()
            .map(|op| (op.kind().key(), float_kernel_available(op))),
    )?;
    Ok(ops)
}

/// Choose the pixel path for a version 2 job under `governor` from the
/// job's peak-live lease schedule. The tiled path tries
/// [`fotella_image::tiled::TILE_EDGE_CANDIDATES`] largest first and takes the
/// first edge whose schedule fits; when none fits, the typed budget error
/// comes back from here, before any pixel is allocated.
pub fn plan_float_work(
    work: &FloatWork<'_>,
    governor: &fotella_core::MemoryGovernor,
) -> Result<fotella_core::PressureDecision> {
    let ops = planned_float_ops(work.record)?;
    let (width, height) = work.source.dimensions();
    let cost = FloatCost {
        ops,
        width,
        height,
        source: work.source,
        export: work.export,
        parity: uses_parity_kernels(work.record),
    };
    Ok(fotella_core::plan_image_work(
        governor.budget_bytes(),
        fotella_core::WorkRequest {
            width,
            height,
            interactive: work.interactive,
            full_export: work.export.is_some(),
            retained_bytes: work.retained_bytes,
            available_temporary_bytes: work.available_temporary_bytes,
            tile_edges: &fotella_image::tiled::TILE_EDGE_CANDIDATES,
        },
        &cost,
    )?)
}

/// The schedule the planner admits for `work` on tiles of `edge`: largest
/// halo, peak-live leased bytes and spill bytes. `None` when the edge cannot
/// carry the halo. Exposed so tests can hold it against the governor's
/// measured peak at any edge.
pub fn tiled_cost(work: &FloatWork<'_>, edge: u32) -> Result<Option<fotella_core::TiledCost>> {
    use fotella_core::WorkCost;
    let ops = planned_float_ops(work.record)?;
    let (width, height) = work.source.dimensions();
    let cost = FloatCost {
        ops,
        width,
        height,
        source: work.source,
        export: work.export,
        parity: uses_parity_kernels(work.record),
    };
    Ok(cost.tiled(edge)?)
}

/// The tile edge and halo an accepted plan selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileGeometry {
    /// Interior tile edge.
    pub edge: u32,
    /// Largest halo any pass of the stack needs.
    pub halo: u32,
}

impl TileGeometry {
    /// The geometry of a tiled plan, or `None` for another path.
    pub fn of(plan: &fotella_core::PressureDecision) -> Option<Self> {
        match plan.path {
            fotella_core::PixelPath::Tiled { edge, halo } => Some(Self { edge, halo }),
            _ => None,
        }
    }
}

/// Apply a pixel-local operation to each tile of `image` in place. The kernel
/// takes a [`LinearImage`], so each tile's interior rows are copied into one;
/// that copy is leased as scratch before it is made.
fn apply_pixel_local_tiled(
    image: &mut fotella_image::tiled::TiledImage,
    governor: &fotella_core::MemoryGovernor,
    mut op_fn: impl FnMut(&mut LinearImage) -> std::result::Result<(), fotella_image::LinearImageError>,
) -> Result<()> {
    let edge = image.tile_edge();
    image.map_tiles_in_place(governor, |_tx, _ty, interior_w, interior_h, tile| {
        if interior_w == 0 || interior_h == 0 {
            return Ok(());
        }
        let rows_len = interior_h * edge as usize;
        let _copy_lease =
            governor.try_acquire(fotella_core::MemoryKind::CpuScratch, (rows_len as u64) * 16)?;
        let sub_vec = tile[..rows_len].to_vec();
        let mut sub = LinearImage::from_linear_rgba(edge, interior_h as u32, sub_vec)?;
        op_fn(&mut sub)?;
        tile[..rows_len].copy_from_slice(sub.pixels());
        Ok(())
    })?;
    Ok(())
}

/// Render a version 2 [`StackRecord`] over a spilled
/// [`fotella_image::tiled::TiledImage`] built to `tiles`, the geometry of an
/// accepted plan. A frame of another edge or halo is refused, and so is a
/// pass that needs a wider halo than the plan admitted.
pub fn render_tiled(
    record: &StackRecord,
    image: fotella_image::tiled::TiledImage,
    source_id: u64,
    governor: &fotella_core::MemoryGovernor,
    tiles: TileGeometry,
) -> Result<fotella_image::tiled::TiledImage> {
    let mut nodes = BackendRecord::default();
    render_tiled_recorded(
        record,
        image,
        source_id,
        governor,
        tiles,
        &Backends::cpu(),
        NodeStage::Export,
        &mut nodes,
    )
}

/// [`render_tiled`], appending one node per operation to `nodes`. Every node
/// runs the canonical CPU kernel; under a GPU or Automatic request a preview
/// node says the tiled path is CPU and an export node says export ignores
/// the preference.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_tiled_recorded(
    record: &StackRecord,
    mut image: fotella_image::tiled::TiledImage,
    source_id: u64,
    governor: &fotella_core::MemoryGovernor,
    tiles: TileGeometry,
    backends: &Backends<'_>,
    stage: NodeStage,
    nodes: &mut BackendRecord,
) -> Result<fotella_image::tiled::TiledImage> {
    use fotella_image::tiled::schedule;
    let ops = planned_float_ops(record)?;
    let parity = uses_parity_kernels(record);
    if (image.tile_edge(), image.halo()) != (tiles.edge, tiles.halo) {
        return Err(EditError::PlanMismatch(format!(
            "frame tiles are edge {} halo {}, the plan selected edge {} halo {}",
            image.tile_edge(),
            image.halo(),
            tiles.edge,
            tiles.halo
        )));
    }
    let needs_halo = |needed: u32| {
        if needed > tiles.halo {
            Err(EditError::PlanMismatch(format!(
                "a pass needs halo {needed}, the plan admitted {}",
                tiles.halo
            )))
        } else {
            Ok(())
        }
    };
    let (width, height) = (image.width(), image.height());
    let frame = FrameMap::from_ops(&ops, width, height, parity);
    for op in &ops {
        let node = cpu_node(
            decl(op, image.width(), image.height(), true),
            stage,
            backends.request,
            Some(TILED_PATH_IS_CPU.to_string()),
        );
        match op {
            Op::Rotate(turn) => {
                let turn = match turn {
                    Rotate::None => continue,
                    Rotate::Cw90 => geometry::QuarterTurn::Cw90,
                    Rotate::Cw180 => geometry::QuarterTurn::Cw180,
                    Rotate::Cw270 => geometry::QuarterTurn::Cw270,
                };
                image = fotella_image::tiled::rotate_tiled(&image, turn, governor)?;
            }
            Op::Flip(f) => {
                if *f != Flip::NONE {
                    image = fotella_image::tiled::flip_tiled(&image, f.h, f.v, governor)?;
                }
            }
            Op::Crop(rect) => {
                let (x, y, w, h) = crop_bounds(image.width(), image.height(), *rect);
                image = fotella_image::tiled::crop_tiled(
                    &image, x as u32, y as u32, w as u32, h as u32, governor,
                )?;
            }
            Op::Straighten(deg) => {
                image =
                    fotella_image::tiled::straighten_tiled_with(&image, *deg, parity, governor)?;
            }
            Op::RedEye(r) if parity => {
                fotella_image::tiled::red_eye_parity_tiled(
                    &mut image,
                    r.strength(),
                    r.regions(),
                    governor,
                )?;
            }
            Op::RedEye(r) => {
                fotella_image::tiled::red_eye_tiled(
                    &mut image,
                    r.strength(),
                    r.regions(),
                    governor,
                )?;
            }
            Op::Retouch(r) => {
                debug_assert_eq!(frame.current_size(), (image.width(), image.height()));
                for patch in r.patches() {
                    if frame.status(patch).heals() {
                        let kernel = if r.adapts() {
                            fotella_image::tiled::retouch_patch_adapted_tiled
                        } else {
                            fotella_image::tiled::retouch_patch_tiled
                        };
                        kernel(
                            &mut image,
                            frame.to_current(patch.target()),
                            frame.to_current(patch.source()),
                            frame.radius_px(patch.radius()),
                            patch.feather(),
                            patch.opacity(),
                            governor,
                        )?;
                    }
                }
            }
            Op::Levels(l) => {
                apply_pixel_local_tiled(&mut image, governor, |sub| {
                    tone::levels(sub, l.black(), l.white())
                })?;
            }
            Op::Exposure(stops) => {
                apply_pixel_local_tiled(&mut image, governor, |sub| tone::exposure(sub, *stops))?;
            }
            Op::Contrast(mult) => {
                apply_pixel_local_tiled(&mut image, governor, |sub| tone::contrast(sub, *mult))?;
            }
            Op::FillLight(amount) if parity => {
                apply_pixel_local_tiled(&mut image, governor, |sub| {
                    tone::fill_light_parity(sub, *amount)
                })?;
            }
            Op::FillLight(amount) => {
                apply_pixel_local_tiled(&mut image, governor, |sub| {
                    tone::fill_light(sub, *amount)
                })?;
            }
            Op::Highlights(amount) if parity => {
                apply_pixel_local_tiled(&mut image, governor, |sub| {
                    tone::highlights_parity(sub, *amount)
                })?;
            }
            Op::Highlights(amount) => {
                apply_pixel_local_tiled(&mut image, governor, |sub| {
                    tone::highlights(sub, *amount)
                })?;
            }
            Op::Shadows(amount) if parity => {
                apply_pixel_local_tiled(&mut image, governor, |sub| {
                    tone::shadows_parity(sub, *amount)
                })?;
            }
            Op::Shadows(amount) => {
                apply_pixel_local_tiled(&mut image, governor, |sub| tone::shadows(sub, *amount))?;
            }
            Op::WhiteBalance(shift) => {
                apply_pixel_local_tiled(&mut image, governor, |sub| {
                    tone::white_balance(sub, *shift)
                })?;
            }
            Op::ColorTemperature(amount) if parity => {
                apply_pixel_local_tiled(&mut image, governor, |sub| {
                    tone::color_temperature_parity(sub, *amount)
                })?;
            }
            Op::ColorTemperature(amount) => {
                apply_pixel_local_tiled(&mut image, governor, |sub| {
                    tone::color_temperature(sub, *amount)
                })?;
            }
            Op::NeutralBalance(balance) if parity => {
                apply_pixel_local_tiled(&mut image, governor, |sub| {
                    tone::neutral_balance_parity(sub, *balance)
                })?;
            }
            Op::NeutralBalance(balance) => {
                apply_pixel_local_tiled(&mut image, governor, |sub| {
                    tone::neutral_balance(sub, *balance)
                })?;
            }
            Op::Saturation(mult) => {
                apply_pixel_local_tiled(&mut image, governor, |sub| tone::saturation(sub, *mult))?;
            }
            Op::Sharpen(amount) => {
                needs_halo(1)?;
                image = fotella_image::tiled::sharpen_to_tiled(&image, *amount, governor)?;
            }
            Op::FilteredBw(f) => {
                apply_pixel_local_tiled(&mut image, governor, |sub| {
                    effects::filtered_bw(sub, f.color(), f.amount())
                })?;
            }
            Op::FocalBw(f) => {
                fotella_image::tiled::focal_bw_tiled(
                    &mut image,
                    f.amount(),
                    f.size(),
                    f.sharpness(),
                    f.centre(),
                    governor,
                )?;
            }
            Op::GraduatedTint(g) => {
                fotella_image::tiled::graduated_tint_tiled(
                    &mut image,
                    g.color(),
                    g.amount(),
                    g.shade(),
                    g.feather(),
                    g.split(),
                    governor,
                )?;
            }
            Op::Sepia(amount) if parity => {
                apply_pixel_local_tiled(&mut image, governor, |sub| {
                    effects::sepia_parity(sub, *amount)
                })?;
            }
            Op::Sepia(amount) => {
                apply_pixel_local_tiled(&mut image, governor, |sub| effects::sepia(sub, *amount))?;
            }
            Op::Warmify(amount) => {
                apply_pixel_local_tiled(&mut image, governor, |sub| {
                    effects::warmify(sub, *amount)
                })?;
            }
            Op::Invert(amount) => {
                apply_pixel_local_tiled(&mut image, governor, |sub| effects::invert(sub, *amount))?;
            }
            Op::Posterize(levels) => {
                apply_pixel_local_tiled(&mut image, governor, |sub| {
                    effects::posterize(sub, *levels)
                })?;
            }
            Op::Pixelate(fraction) => {
                let block = fotella_image::pixelate_block(*fraction, image.width(), image.height());
                if *fraction != 0.0 && block > 1 {
                    needs_halo(block)?;
                }
                image = fotella_image::tiled::pixelate_tiled(&image, *fraction, governor)?;
            }
            Op::Infrared(amount) => {
                apply_pixel_local_tiled(&mut image, governor, |sub| {
                    effects::infrared(sub, *amount)
                })?;
            }
            Op::HeatMap(amount) => {
                apply_pixel_local_tiled(&mut image, governor, |sub| {
                    effects::heat_map(sub, *amount)
                })?;
            }
            Op::DuoTone(amount) => {
                apply_pixel_local_tiled(&mut image, governor, |sub| {
                    effects::duo_tone(sub, *amount)
                })?;
            }
            Op::PencilSketch(amount) => {
                if *amount != 0.0 {
                    needs_halo(fotella_image::sketch_radius(image.width(), image.height()))?;
                }
                image = fotella_image::tiled::pencil_sketch_tiled(&image, *amount, governor)?;
            }
            Op::Neon(amount) => {
                if *amount != 0.0 {
                    needs_halo(1)?;
                }
                image = fotella_image::tiled::neon_tiled(&image, *amount, governor)?;
            }
            Op::ComicBook(amount) => {
                if *amount != 0.0 {
                    needs_halo(1)?;
                }
                image = fotella_image::tiled::comic_book_tiled(&image, *amount, governor)?;
            }
            Op::Boost(amount) => {
                apply_pixel_local_tiled(&mut image, governor, |sub| {
                    effects::local_look(sub, fotella_image::LocalLook::Boost, *amount)
                })?;
            }
            Op::CrossProcess(amount) => {
                apply_pixel_local_tiled(&mut image, governor, |sub| {
                    effects::local_look(sub, fotella_image::LocalLook::CrossProcess, *amount)
                })?;
            }
            Op::Sixties(amount) => {
                apply_pixel_local_tiled(&mut image, governor, |sub| {
                    effects::local_look(sub, fotella_image::LocalLook::Sixties, *amount)
                })?;
            }
            Op::Lomo(amount) => {
                fotella_image::tiled::lomo_tiled(&mut image, *amount, governor)?;
            }
            Op::Soften(_) | Op::Orton(_) | Op::Hdr(_) | Op::Holga(_) => {
                if let Some((look, amount)) = blur_look_of(op) {
                    if amount != 0.0 {
                        needs_halo(look.radius(image.width(), image.height()))?;
                    }
                    image = fotella_image::tiled::blur_look_tiled(&image, look, amount, governor)?;
                }
            }
            Op::FocalZoom(amount) => {
                needs_halo(fotella_image::zoom_reach(
                    image.width(),
                    image.height(),
                    *amount,
                ))?;
                image = fotella_image::tiled::focal_zoom_tiled(&image, *amount, governor)?;
            }
            Op::Vignette(v) => {
                fotella_image::tiled::vignette_tiled(
                    &mut image,
                    v.amount(),
                    v.size(),
                    v.color(),
                    governor,
                )?;
            }
            Op::Border(_)
            | Op::Polaroid(_)
            | Op::DropShadow(_)
            | Op::MuseumMatte(_)
            | Op::Cinemascope(_) => {
                if let Some(layout) = op.frame_layout(image.width(), image.height()) {
                    if layout.resamples() {
                        image =
                            fotella_image::tiled::frame_resample_tiled(&image, &layout, governor)?;
                    } else {
                        fotella_image::tiled::frame_overlay_tiled(&mut image, &layout, governor)?;
                    }
                }
            }
            Op::Tint(t) if parity => {
                apply_pixel_local_tiled(&mut image, governor, |sub| {
                    effects::tint_parity(sub, t.color(), t.amount())
                })?;
            }
            Op::Tint(t) => {
                apply_pixel_local_tiled(&mut image, governor, |sub| {
                    effects::tint(sub, t.color(), t.amount())
                })?;
            }
            Op::SoftFocus(s) if parity => {
                fotella_image::tiled::soft_focus_parity_tiled(
                    &mut image,
                    s.amount(),
                    s.size(),
                    s.sharpness(),
                    s.centre(),
                    governor,
                )?;
            }
            Op::SoftFocus(s) => {
                if s.amount() != 0.0 {
                    needs_halo(schedule::soft_focus_radius(image.width(), image.height()))?;
                }
                image = fotella_image::tiled::soft_focus_tiled(
                    &image,
                    s.amount(),
                    s.size(),
                    s.sharpness(),
                    s.centre(),
                    governor,
                )?;
            }
            Op::Glow(g) => {
                if g.intensity() != 0.0 {
                    needs_halo(schedule::glow_radius(
                        g.radius(),
                        image.width(),
                        image.height(),
                    ))?;
                }
                image =
                    fotella_image::tiled::glow_tiled(&image, g.intensity(), g.radius(), governor)?;
            }
            Op::FilmGrain(g) if parity => {
                fotella_image::tiled::film_grain_parity_tiled(
                    &mut image,
                    g.amount(),
                    g.seed(),
                    source_id,
                    governor,
                )?;
            }
            Op::FilmGrain(g) => {
                fotella_image::tiled::film_grain_tiled(
                    &mut image,
                    g.amount(),
                    g.seed(),
                    source_id,
                    governor,
                )?;
            }
            Op::Text(text) => {
                crate::text::render_text_tiled(&mut image, text, governor)?;
            }
        }
        nodes.push(node);
    }
    Ok(image)
}

/// Render a version 2 record contiguous and governed: used by the executor's
/// contiguous and proxy paths.
pub(crate) fn render_contiguous(
    record: &StackRecord,
    image: fotella_image::tiled::LeasedImage,
    source_id: u64,
    governor: &fotella_core::MemoryGovernor,
    backends: &Backends<'_>,
    stage: NodeStage,
    nodes: &mut BackendRecord,
) -> Result<fotella_image::tiled::LeasedImage> {
    let ops = planned_float_ops(record)?;
    render_contiguous_governed(
        &ops,
        image,
        source_id,
        uses_parity_kernels(record),
        governor,
        backends,
        stage,
        nodes,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WI-14a: the capability query agrees with what each record accepts.
    /// Version 3 refuses exactly a non-identity Retouch, and version 1 and 2
    /// accept it.
    #[test]
    fn op_capable_agrees_with_the_records() {
        for kind in OpKind::ALL {
            assert!(op_capable(RenderVersion::V1, kind), "{kind:?} on V1");
            assert_eq!(op_capable(RenderVersion::V2, kind), float_kernel_for(kind));
            assert_eq!(
                op_capable(RenderVersion::V3, kind),
                float_kernel_for(kind) && kind != OpKind::Retouch,
                "{kind:?} on V3"
            );
        }
        let patch = crate::op::Patch::new([0.5, 0.5], [0.2, 0.2], 0.05, 0.02, 1.0).unwrap();
        let retouch = Op::Retouch(crate::op::RetouchStack::from_patches(vec![patch]).unwrap());
        assert!(crate::version::FinalCropStack::from_ops([retouch.clone()]).is_err());
        assert!(crate::version::FloatStack::from_ops([retouch.clone()]).is_ok());
        assert!(EditStack::from_ops([retouch]).is_ok());
    }

    /// Requirement Q4: the reference refuses Retouch on V3, as `render_float_v3`
    /// does. Only this crate can still build such a record, since Q3 closes every
    /// public path, so the backstop is tested here.
    #[test]
    fn the_linear_reference_refuses_retouch_on_v3() {
        let patch = crate::op::Patch::new([0.5, 0.5], [0.2, 0.2], 0.05, 0.02, 1.0).unwrap();
        let retouch = Op::Retouch(crate::op::RetouchStack::from_patches(vec![patch]).unwrap());
        let record = StackRecord::V3(crate::version::FinalCropStack::from_inner(
            crate::version::FloatStack::from_ops([retouch]).unwrap(),
        ));
        let image = LinearImage::from_srgb8(2, 2, &[255u8; 16]).unwrap();
        assert_eq!(
            render_linear_diagnostic(&record, image, 0).unwrap_err(),
            EditError::NotInRenderVersion {
                op: "retouch",
                version: 3,
            }
        );
    }

    #[test]
    fn synthetic_unported_v2_op_is_rejected() {
        assert_eq!(
            ensure_float_kernels([("synthetic_unported", false)]),
            Err(EditError::NotInRenderVersion {
                op: "synthetic_unported",
                version: 2,
            })
        );
    }
}
