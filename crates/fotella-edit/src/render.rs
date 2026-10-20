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
//! first (rotate, crop, straighten), then red eye (it reads source colours) and
//! levels (auto contrast), then tone (exposure, contrast, fill light,
//! highlights, shadows), colour (legacy white balance, colour temperature,
//! neutral balance, saturation), and effects (sharpen, filtered black and
//! white, focal black and white, graduated tint, sepia, tint, soft focus, glow,
//! film grain). Soft focus then glow are whole-buffer blurs placed after all
//! colour work (glow after soft focus so the bloom is not blurred twice).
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

use crate::op::{Band, CropRect, Op, Rotate};
use crate::record::EditStack;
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

    // Geometry first, in canonical order: rotate, crop, straighten.
    for op in stack.ops() {
        match op {
            Op::Rotate(r) => {
                let (nw, nh, nb) = rotate(w, h, &buf, r);
                w = nw;
                h = nh;
                buf = nb;
            }
            Op::Crop(rect) => {
                let (nw, nh, nb) = crop(w, h, &buf, rect);
                w = nw;
                h = nh;
                buf = nb;
            }
            Op::Straighten(deg) => {
                let (nw, nh, nb) = straighten(w, h, &buf, deg);
                w = nw;
                h = nh;
                buf = nb;
            }
            // Tone and colour are applied below, after geometry.
            _ => {}
        }
    }

    apply_in_place(stack, &mut buf, w, h, source_id, Band::whole(h));

    (w, h, buf)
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
/// `SoftFocus` and `Glow` are whole-buffer blurs that callers must not band:
/// run them as a separate pass over the whole image (debug builds assert). A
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
    apply_in_place(stack, rgba, width, height, source_id, band);
}

/// Tone, colour and effects, in place, dimensions unchanged.
fn apply_in_place(stack: &EditStack, buf: &mut [u8], w: u32, h: u32, source_id: u64, band: Band) {
    for op in stack.ops() {
        match op {
            Op::RedEye(r) => pixel::red_eye(buf, w, band, r.strength(), r.regions()),
            Op::Levels(l) => pixel::levels(buf, l.black(), l.white()),
            Op::Exposure(stops) => exposure(buf, stops),
            Op::Contrast(mult) => contrast(buf, mult),
            Op::WhiteBalance(shift) => white_balance(buf, shift),
            Op::Saturation(mult) => saturation(buf, mult),
            Op::FillLight(amount) => pixel::fill_light(buf, amount),
            Op::Highlights(amount) => pixel::highlights(buf, amount),
            Op::Shadows(amount) => pixel::shadows(buf, amount),
            Op::ColorTemperature(amount) => pixel::color_temperature(buf, amount),
            Op::NeutralBalance(balance) => pixel::neutral_balance(buf, balance),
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
                pixel::soft_focus(buf, w, h, s.amount(), s.size(), s.sharpness(), s.centre());
            }
            Op::Glow(g) => {
                debug_assert!(
                    band.top == 0 && band.full_height == h,
                    "Glow is a whole-buffer op and must not be banded"
                );
                pixel::glow(buf, w, h, g.intensity(), g.radius());
            }
            Op::Sepia(amount) => pixel::sepia(buf, amount),
            Op::Tint(tint) => pixel::tint(buf, tint.color(), tint.amount()),
            Op::FilmGrain(grain) => {
                pixel::film_grain(buf, w, h, grain.amount(), grain.seed(), source_id);
            }
            _ => {}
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

/// Crop to a normalised rectangle. The rectangle is mapped to integer pixel
/// bounds and clamped to at least one pixel in each axis so a render can never
/// produce an empty buffer.
fn crop(w: u32, h: u32, src: &[u8], rect: CropRect) -> (u32, u32, Vec<u8>) {
    let wu = w as usize;
    let x0 = (rect.x * w as f32).round().clamp(0.0, (w - 1) as f32) as usize;
    let y0 = (rect.y * h as f32).round().clamp(0.0, (h - 1) as f32) as usize;
    let cw = ((rect.w * w as f32).round() as usize).clamp(1, wu - x0);
    let ch = ((rect.h * h as f32).round() as usize).clamp(1, h as usize - y0);

    let mut dst = vec![0u8; cw * ch * 4];
    for y in 0..ch {
        let src_row = ((y0 + y) * wu + x0) * 4;
        let dst_row = (y * cw) * 4;
        dst[dst_row..dst_row + cw * 4].copy_from_slice(&src[src_row..src_row + cw * 4]);
    }
    (cw as u32, ch as u32, dst)
}

/// Straighten: rotate about the centre by `deg` degrees and grow the canvas to
/// the rotated bounding box, sampling bilinearly and filling exposed corners
/// with transparent pixels. Zero degrees is a no-op (the stack never stores it,
/// but guard anyway).
fn straighten(w: u32, h: u32, src: &[u8], deg: f32) -> (u32, u32, Vec<u8>) {
    if deg == 0.0 {
        return (w, h, src.to_vec());
    }
    let theta = (deg as f64).to_radians();
    let (sin, cos) = theta.sin_cos();
    let (wf, hf) = (w as f64, h as f64);

    // Bounding box of the rotated image.
    let nw_f = wf * cos.abs() + hf * sin.abs();
    let nh_f = wf * sin.abs() + hf * cos.abs();
    let nw = nw_f.ceil().max(1.0) as u32;
    let nh = nh_f.ceil().max(1.0) as u32;

    let (wu, hu) = (w as usize, h as usize);
    let src_cx = wf / 2.0;
    let src_cy = hf / 2.0;
    let dst_cx = nw as f64 / 2.0;
    let dst_cy = nh as f64 / 2.0;

    // Sample the source by rotating each destination pixel back by -theta.
    let sample = |fx: f64, fy: f64| -> [u8; 4] {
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
            let sx = rx * cos + ry * sin + src_cx - 0.5;
            let sy = -rx * sin + ry * cos + src_cy - 0.5;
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
