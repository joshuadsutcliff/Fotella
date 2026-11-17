//! Effect kernels: sharpen, filtered bw, focal bw, graduated tint, sepia, tint,
//! soft focus, glow, film grain and red eye.
//!
//! Each is the render version 1 byte kernel in `ops` ported to linear `f32`
//! over a whole [`LinearImage`]: the same maths and parameters, but no per-op
//! decode or encode, no clamp of pixel values and no rounding. Position
//! dependent kernels measure position as v1 does with `Band::whole(height)`.
//!
//! v1 inputs were always in `[0, 1]`; v2 pixels may exceed 1 or go below 0. A
//! pixel value is never clamped. Where v1 uses a pixel-derived value as an
//! interpolation fraction or mask, only that derived fraction is clamped to
//! its v1 domain `[0, 1]`; each kernel documents which. Parameters are
//! validated as finite before any pixel is touched, a zero or identity
//! parameter returns early leaving the image bit-identical, every output
//! channel is kept finite, and alpha is never written.

use crate::float::{check_finite, finite_or_saturate};
use crate::linear::{LinearImage, LinearImageError};
use crate::ops::{
    box_blur, comic_rgb, decode_unit, duo_tone_rgb, encode_unit, filtered_bw_weights,
    frame_bilinear, heat_map_rgb, infrared_rgb, invert_rgb, lerp3, luminance, neon_rgb,
    pixelate_block, posterize_rgb, sepia_parity_rgb, sketch_blur, sketch_rgb, smoothstep,
    sobel_field, splitmix64, srgb_to_linear, tint_parity_offsets, tint_parity_rgb, tint_shadow,
    vignette_weight, warmify_rgb, FrameLayout, FrameSample,
};

const SEPIA_SHADOW: [f32; 3] = [0.035, 0.012, 0.004];
const SEPIA_HIGHLIGHT: [f32; 3] = [1.0, 0.78, 0.48];

/// Clamp a pixel-derived fraction to `[0, 1]`; NaN becomes 0.
fn frac01(v: f32) -> f32 {
    if v.is_nan() {
        0.0
    } else {
        v.clamp(0.0, 1.0)
    }
}

/// `a + (b - a) * t` in `f64`, so a huge `b - a` cannot overflow, kept finite.
fn lerp_ch(a: f32, b: f32, t: f32) -> f32 {
    let (a64, b64) = (a as f64, b as f64);
    finite_or_saturate((a64 + (b64 - a64) * t as f64) as f32, a)
}

fn check_all(params: &[(&'static str, f32)]) -> Result<(), LinearImageError> {
    for &(name, value) in params {
        check_finite(name, value)?;
    }
    Ok(())
}

/// Radial mask shared by focal black and white and soft focus:
/// `m = amount * smoothstep(size, size + delta, d)`.
struct Radial {
    cx: f32,
    cy: f32,
    half_span: f32,
    delta: f32,
    amount: f32,
    size: f32,
}

impl Radial {
    fn new(image: &LinearImage, amount: f32, size: f32, sharpness: f32, centre: [f32; 2]) -> Self {
        let (w, h) = (image.width() as f32, image.height() as f32);
        Self {
            cx: centre[0] * w,
            cy: centre[1] * h,
            half_span: 0.5 * w.max(h),
            delta: (0.60 * (1.0 - sharpness)).max(0.02),
            amount,
            size,
        }
    }

    fn mask(&self, x: usize, y: usize) -> f32 {
        let d = (x as f32 + 0.5 - self.cx).hypot(y as f32 + 0.5 - self.cy) / self.half_span;
        self.amount * smoothstep(self.size, self.size + self.delta, d)
    }
}

/// Radius-1 Gaussian unsharp mask, per channel, on linear light. The 3x3
/// separable `[1, 2, 1] / 4` blur clamps at the image edges and the result is
/// `c + amount * (c - blurred)`. Arithmetic is `f64` internally so extreme
/// values cannot overflow. No clamp. `amount == 0` is a bit-identical no-op.
pub fn sharpen(image: &mut LinearImage, amount: f32) -> Result<(), LinearImageError> {
    check_finite("amount", amount)?;
    if amount == 0.0 {
        return Ok(());
    }
    let (w, h) = (image.width() as usize, image.height() as usize);
    let px = image.pixels_mut();
    let src: Vec<[f64; 3]> = px
        .iter()
        .map(|p| [p[0] as f64, p[1] as f64, p[2] as f64])
        .collect();
    let mut horizontal = vec![[0.0f64; 3]; w * h];
    for y in 0..h {
        for x in 0..w {
            let left = src[y * w + x.saturating_sub(1)];
            let mid = src[y * w + x];
            let right = src[y * w + (x + 1).min(w - 1)];
            for c in 0..3 {
                horizontal[y * w + x][c] = (left[c] + 2.0 * mid[c] + right[c]) * 0.25;
            }
        }
    }
    for (i, p) in px.iter_mut().enumerate() {
        let (y, x) = (i / w, i % w);
        let top = horizontal[y.saturating_sub(1) * w + x];
        let mid = horizontal[y * w + x];
        let bottom = horizontal[(y + 1).min(h - 1) * w + x];
        for c in 0..3 {
            let blurred = (top[c] + 2.0 * mid[c] + bottom[c]) * 0.25;
            let out = src[i][c] + amount as f64 * (src[i][c] - blurred);
            p[c] = finite_or_saturate(out as f32, p[c]);
        }
    }
    Ok(())
}

/// Black and white through a coloured optical filter, on linear light. The
/// weights are `ops`' `filtered_bw_weights` (`color` is an sRGB byte colour,
/// decoded as in v1). The grey is the weighted sum of the channels and the
/// result blends from the pixel to that grey by `amount`. `amount == 1`
/// returns `[y; 3]` exactly. No fraction derived from a pixel is used, so
/// nothing is clamped. `amount == 0` is a no-op.
pub fn filtered_bw(
    image: &mut LinearImage,
    color: [u8; 3],
    amount: f32,
) -> Result<(), LinearImageError> {
    check_finite("amount", amount)?;
    if amount == 0.0 {
        return Ok(());
    }
    let wt = filtered_bw_weights(color);
    for p in image.pixels_mut() {
        let y = grey(p, wt);
        write_grey(p, y, amount);
    }
    Ok(())
}

fn grey(p: &[f32; 4], wt: [f32; 3]) -> f32 {
    let y = wt[0] as f64 * p[0] as f64 + wt[1] as f64 * p[1] as f64 + wt[2] as f64 * p[2] as f64;
    finite_or_saturate(y as f32, p[0])
}

fn write_grey(p: &mut [f32; 4], y: f32, amount: f32) {
    if amount == 1.0 {
        p[..3].fill(y);
    } else {
        for v in p.iter_mut().take(3) {
            *v = lerp_ch(*v, y, amount);
        }
    }
}

/// Keep colour inside a radial region and go Rec.709 monochrome outside it,
/// with v1's mask `m = amount * smoothstep(size, size + delta, d)`,
/// `delta = max(0.60 * (1 - sharpness), 0.02)`, `d` the pixel-centre distance
/// from `centre` over half the longer side. Pixels with `m == 0` are
/// untouched; `m == 1` returns `[y; 3]` exactly. No derived fraction depends
/// on a pixel, so nothing is clamped. `amount == 0` is a no-op.
pub fn focal_bw(
    image: &mut LinearImage,
    amount: f32,
    size: f32,
    sharpness: f32,
    centre: [f32; 2],
) -> Result<(), LinearImageError> {
    check_all(&[
        ("amount", amount),
        ("size", size),
        ("sharpness", sharpness),
        ("centre_x", centre[0]),
        ("centre_y", centre[1]),
    ])?;
    if amount == 0.0 {
        return Ok(());
    }
    let radial = Radial::new(image, amount, size, sharpness, centre);
    let w = image.width() as usize;
    for (i, p) in image.pixels_mut().iter_mut().enumerate() {
        let m = radial.mask(i % w, i / w);
        if m == 0.0 {
            continue;
        }
        let y = finite_or_saturate(luminance([p[0], p[1], p[2]]), p[0]);
        write_grey(p, y, m);
    }
    Ok(())
}

/// Graduated tint: a coloured, darkened band fading out down the frame, as v1.
/// With `T` the decoded linear `color`, row `r` has `v = (r + 0.5) / height`,
/// `w = amount * smoothstep(-delta, delta, split - v)`,
/// `delta = max(0.5 * feather, 0.01)`, and a pixel `I` with luminance `Y`
/// becomes `lerp(I, D, w)` with
/// `D_c = lerp(I_c * T_c, Y * T_c, 0.5) * (1 - 0.5 * shade)`. Rows with
/// `w == 0` are untouched. Nothing derived from a pixel is used as a fraction,
/// so nothing is clamped. `amount == 0` is a no-op.
pub fn graduated_tint(
    image: &mut LinearImage,
    color: [u8; 3],
    amount: f32,
    shade: f32,
    feather: f32,
    split: f32,
) -> Result<(), LinearImageError> {
    check_all(&[
        ("amount", amount),
        ("shade", shade),
        ("feather", feather),
        ("split", split),
    ])?;
    if amount == 0.0 {
        return Ok(());
    }
    let target = tint_target(color);
    let (w, full) = (image.width() as usize, image.height() as f32);
    let delta = (0.5 * feather).max(0.01);
    let keep = 1.0 - 0.5 * shade;
    for (r, row) in image.pixels_mut().chunks_exact_mut(w).enumerate() {
        let v = (r as f32 + 0.5) / full;
        let wgt = amount * smoothstep(-delta, delta, split - v);
        if wgt == 0.0 {
            continue;
        }
        for p in row {
            let y = finite_or_saturate(luminance([p[0], p[1], p[2]]), p[0]);
            for c in 0..3 {
                let a = p[c] as f64 * target[c] as f64;
                let b = y as f64 * target[c] as f64;
                let dark = ((a + (b - a) * 0.5) * keep as f64) as f32;
                p[c] = lerp_ch(p[c], finite_or_saturate(dark, p[c]), wgt);
            }
        }
    }
    Ok(())
}

fn tint_target(color: [u8; 3]) -> [f32; 3] {
    color.map(srgb_to_linear)
}

/// Duotone from linear luminance `Y` between fixed endpoints: warm brown-black
/// to cream-white, blended in by `amount`. The luminance is the interpolation
/// fraction, so it is clamped to `[0, 1]` (NaN to 0); the pixel is not.
/// `amount == 0` is a no-op.
pub fn sepia(image: &mut LinearImage, amount: f32) -> Result<(), LinearImageError> {
    check_finite("amount", amount)?;
    if amount == 0.0 {
        return Ok(());
    }
    for p in image.pixels_mut() {
        let t = frac01(luminance([p[0], p[1], p[2]]));
        let duo = lerp3(SEPIA_SHADOW, SEPIA_HIGHLIGHT, t);
        for c in 0..3 {
            p[c] = lerp_ch(p[c], duo[c], amount);
        }
    }
    Ok(())
}

/// Sepia with Picasa parity (render version 5; version 4 is the byte twin).
/// The maths is [`crate::ops::sepia_parity_rgb`], the one parity function. The
/// result is clamped to `[0, 1]`; `amount == 0` is a no-op. [`sepia`] is
/// untouched and stays the kernel for versions 1 to 3.
pub fn sepia_parity(image: &mut LinearImage, amount: f32) -> Result<(), LinearImageError> {
    check_finite("amount", amount)?;
    if amount == 0.0 {
        return Ok(());
    }
    for p in image.pixels_mut() {
        let rgb = [p[0], p[1], p[2]];
        let rgb = if rgb.iter().all(|v| v.is_finite()) {
            rgb
        } else {
            [0.0; 3]
        };
        let out = sepia_parity_rgb(rgb, amount);
        for c in 0..3 {
            p[c] = finite_or_saturate(out[c], p[c]);
        }
    }
    Ok(())
}

/// Warmify (Picasa's warm tone). The maths is [`crate::ops::warmify_rgb`], the
/// one function. The result is clamped to `[0, 1]`; `amount == 0` is a no-op.
pub fn warmify(image: &mut LinearImage, amount: f32) -> Result<(), LinearImageError> {
    check_finite("amount", amount)?;
    if amount == 0.0 {
        return Ok(());
    }
    for p in image.pixels_mut() {
        let rgb = [p[0], p[1], p[2]];
        let rgb = if rgb.iter().all(|v| v.is_finite()) {
            rgb
        } else {
            [0.0; 3]
        };
        let out = warmify_rgb(rgb, amount);
        for c in 0..3 {
            p[c] = finite_or_saturate(out[c], p[c]);
        }
    }
    Ok(())
}

/// Vignette, the float twin of [`crate::ops::vignette`]: the mask is
/// [`crate::ops::vignette_weight`] from the position in the whole frame, and the
/// pixel is pulled toward `color` on its encoded value. Pixels with zero weight
/// are untouched; `amount == 0` is a no-op.
pub fn vignette(
    image: &mut LinearImage,
    amount: f32,
    size: f32,
    color: [u8; 3],
) -> Result<(), LinearImageError> {
    check_all(&[("amount", amount), ("size", size)])?;
    if amount == 0.0 {
        return Ok(());
    }
    let (w, h) = (image.width() as usize, image.height() as usize);
    let target = color.map(|c| f32::from(c) / 255.0);
    for (i, p) in image.pixels_mut().iter_mut().enumerate() {
        let wgt = vignette_weight(i % w, i / w, w, h, amount, size);
        if wgt == 0.0 {
            continue;
        }
        vignette_pixel(p, target, wgt);
    }
    Ok(())
}

/// Pull one linear pixel toward the encoded `target` by `wgt`. Shared with the
/// tiled kernel.
pub(crate) fn vignette_pixel(p: &mut [f32; 4], target: [f32; 3], wgt: f32) {
    for c in 0..3 {
        let e = encode_unit(finite_or_saturate(p[c], 0.0).clamp(0.0, 1.0));
        p[c] = decode_unit(e + (target[c] - e) * wgt);
    }
}

/// Frame effects on a linear image, the float twin of [`crate::ops::frame`]:
/// [`FrameLayout::sample`] places every pixel, flat colours are written as the
/// linear value of their encoded channels, and the scaled-down photo is
/// interpolated bilinearly on the encoded values (as the byte kernel does)
/// and decoded again. A flat colour is fully opaque. The layout must have
/// been built for this image's size, or the image is left alone.
pub fn frame(image: &mut LinearImage, layout: &FrameLayout) -> Result<(), LinearImageError> {
    let (w, h) = (image.width() as usize, image.height() as usize);
    if layout.size() != (w, h) {
        return Ok(());
    }
    if !layout.resamples() {
        for (i, p) in image.pixels_mut().iter_mut().enumerate() {
            if let FrameSample::Colour(c) = layout.sample(i % w, i / w) {
                frame_colour(p, c);
            }
        }
        return Ok(());
    }
    let src = image.pixels().to_vec();
    for (i, p) in image.pixels_mut().iter_mut().enumerate() {
        match layout.sample(i % w, i / w) {
            FrameSample::Keep => {}
            FrameSample::Colour(c) => frame_colour(p, c),
            FrameSample::Photo { x, y } => {
                let mut fetch = |xx: usize, yy: usize| frame_encoded(src[yy * w + xx]);
                *p = frame_decoded(frame_bilinear(&mut fetch, x, y, w, h));
            }
        }
    }
    Ok(())
}

/// Write the encoded colour `c` into a linear pixel, opaque. Shared with the
/// tiled kernel.
pub(crate) fn frame_colour(p: &mut [f32; 4], c: [f32; 3]) {
    *p = [decode_unit(c[0]), decode_unit(c[1]), decode_unit(c[2]), 1.0];
}

/// A linear pixel as the encoded channels a frame interpolates. Shared with
/// the tiled kernel.
pub(crate) fn frame_encoded(p: [f32; 4]) -> [f32; 4] {
    let e = |v: f32| encode_unit(finite_or_saturate(v, 0.0).clamp(0.0, 1.0));
    [e(p[0]), e(p[1]), e(p[2]), p[3]]
}

/// The inverse of [`frame_encoded`]. Shared with the tiled kernel.
pub(crate) fn frame_decoded(v: [f32; 4]) -> [f32; 4] {
    [
        decode_unit(v[0]),
        decode_unit(v[1]),
        decode_unit(v[2]),
        v[3],
    ]
}

/// Invert Colors on a linear image: [`crate::ops::invert_rgb`] per pixel.
pub fn invert(image: &mut LinearImage, amount: f32) -> Result<(), LinearImageError> {
    check_finite("amount", amount)?;
    if amount == 0.0 {
        return Ok(());
    }
    for p in image.pixels_mut() {
        let rgb = [p[0], p[1], p[2]];
        let rgb = if rgb.iter().all(|v| v.is_finite()) {
            rgb
        } else {
            [0.0; 3]
        };
        let out = invert_rgb(rgb, amount);
        p[..3].copy_from_slice(&out);
    }
    Ok(())
}

/// Posterize on a linear image: [`crate::ops::posterize_rgb`] per pixel.
pub fn posterize(image: &mut LinearImage, levels: u8) -> Result<(), LinearImageError> {
    if levels == 0 {
        return Ok(());
    }
    for p in image.pixels_mut() {
        let rgb = [p[0], p[1], p[2]];
        let rgb = if rgb.iter().all(|v| v.is_finite()) {
            rgb
        } else {
            [0.0; 3]
        };
        let out = posterize_rgb(rgb, levels);
        p[..3].copy_from_slice(&out);
    }
    Ok(())
}

/// Pixelate on a linear image, the float twin of [`crate::ops::pixelate`]: each
/// `block` by `block` cell, anchored at the frame's top-left, becomes its mean
/// (summed in `f64`, row by row). Alpha is not written. `fraction == 0` or a
/// block of one pixel is a no-op.
pub fn pixelate(image: &mut LinearImage, fraction: f32) -> Result<(), LinearImageError> {
    check_finite("fraction", fraction)?;
    let (w, h) = (image.width() as usize, image.height() as usize);
    let block = pixelate_block(fraction, image.width(), image.height()) as usize;
    if fraction == 0.0 || block <= 1 {
        return Ok(());
    }
    let px = image.pixels_mut();
    for by in (0..h).step_by(block) {
        let y1 = (by + block).min(h);
        for bx in (0..w).step_by(block) {
            let x1 = (bx + block).min(w);
            let mut sum = [0.0f64; 3];
            for y in by..y1 {
                for x in bx..x1 {
                    for c in 0..3 {
                        sum[c] += f64::from(px[y * w + x][c]);
                    }
                }
            }
            let n = ((y1 - by) * (x1 - bx)) as f64;
            let out = sum.map(|s| finite_or_saturate((s / n) as f32, 0.0));
            for y in by..y1 {
                for x in bx..x1 {
                    px[y * w + x][..3].copy_from_slice(&out);
                }
            }
        }
    }
    Ok(())
}

/// User-colour duotone: the decoded sRGB `color` times 0.08 is the shadow
/// endpoint and white is the highlight endpoint, blended in by `amount`. The
/// luminance is the interpolation fraction, so it is clamped to `[0, 1]` (NaN
/// to 0); the pixel is not. `amount == 0` is a no-op.
pub fn tint(image: &mut LinearImage, color: [u8; 3], amount: f32) -> Result<(), LinearImageError> {
    check_finite("amount", amount)?;
    if amount == 0.0 {
        return Ok(());
    }
    let shadow = tint_shadow(color);
    for p in image.pixels_mut() {
        let t = frac01(luminance([p[0], p[1], p[2]]));
        let duo = lerp3(shadow, [1.0; 3], t);
        for c in 0..3 {
            p[c] = lerp_ch(p[c], duo[c], amount);
        }
    }
    Ok(())
}

/// Tint with Picasa parity (render version 5; version 4 is the byte twin).
/// The maths is [`crate::ops::tint_parity_rgb`], the one parity function. The
/// result is clamped to `[0, 1]`; `amount == 0` is a no-op. [`tint`] is
/// untouched and stays the kernel for versions 1 to 3.
pub fn tint_parity(
    image: &mut LinearImage,
    color: [u8; 3],
    amount: f32,
) -> Result<(), LinearImageError> {
    check_finite("amount", amount)?;
    if amount == 0.0 {
        return Ok(());
    }
    let offsets = tint_parity_offsets(color);
    for p in image.pixels_mut() {
        let rgb = [p[0], p[1], p[2]];
        let rgb = if rgb.iter().all(|v| v.is_finite()) {
            rgb
        } else {
            [0.0; 3]
        };
        let out = tint_parity_rgb(rgb, offsets, amount);
        for c in 0..3 {
            p[c] = finite_or_saturate(out[c], p[c]);
        }
    }
    Ok(())
}

/// Three box passes of radius `r` over the RGB of the image, as v1.
fn blurred_rgb(plane: &[[f32; 3]], w: usize, h: usize, r: usize) -> Vec<[f32; 3]> {
    let mut out = plane.to_vec();
    let mut scratch = vec![[0.0f32; 3]; w * h];
    for _ in 0..3 {
        box_blur(&mut out, w, h, r, &mut scratch);
    }
    out
}

fn rgb_plane(image: &LinearImage) -> Vec<[f32; 3]> {
    image.pixels().iter().map(|p| [p[0], p[1], p[2]]).collect()
}

/// Soft focus: blend a three-pass box blur (radius
/// `max(1, round(0.02 * max(W, H)))`) back over the photo outside v1's radial
/// region, `lerp(sharp, blurred, m)` with `m` the `focal_bw` mask. Pixels with
/// `m == 0` are untouched. No derived fraction depends on a pixel, so nothing
/// is clamped. `amount == 0` is a no-op.
pub fn soft_focus(
    image: &mut LinearImage,
    amount: f32,
    size: f32,
    sharpness: f32,
    centre: [f32; 2],
) -> Result<(), LinearImageError> {
    check_all(&[
        ("amount", amount),
        ("size", size),
        ("sharpness", sharpness),
        ("centre_x", centre[0]),
        ("centre_y", centre[1]),
    ])?;
    if amount == 0.0 {
        return Ok(());
    }
    let (w, h) = (image.width() as usize, image.height() as usize);
    let radial = Radial::new(image, amount, size, sharpness, centre);
    let blurred = blurred_rgb(
        &rgb_plane(image),
        w,
        h,
        ((0.02 * w.max(h) as f64).round() as usize).max(1),
    );
    for (i, p) in image.pixels_mut().iter_mut().enumerate() {
        let m = radial.mask(i % w, i / w);
        if m == 0.0 {
            continue;
        }
        for c in 0..3 {
            p[c] = lerp_ch(p[c], blurred[i][c], m);
        }
    }
    Ok(())
}

/// Picasa-parity soft focus (render version 5): the one parity kernel of
/// `ops::soft_focus_with` with `parity` (see `ops::SoftFocusParityBlur`,
/// `ops::soft_focus_parity_mask` and `ops::soft_focus_parity_code`), run on
/// the 8-bit codes each pixel would encode to, so a version 5 render writes
/// the same bytes as version 4 for the same input. `amount == 0` is a no-op.
pub fn soft_focus_parity(
    image: &mut LinearImage,
    amount: f32,
    size: f32,
    sharpness: f32,
    centre: [f32; 2],
) -> Result<(), LinearImageError> {
    check_all(&[
        ("amount", amount),
        ("size", size),
        ("sharpness", sharpness),
        ("centre_x", centre[0]),
        ("centre_y", centre[1]),
    ])?;
    if amount == 0.0 {
        return Ok(());
    }
    let (width, height) = (image.width(), image.height());
    let w = width as usize;
    let mut blur = crate::ops::SoftFocusParityBlur::new(width, height);
    for (i, p) in image.pixels().iter().enumerate() {
        let code = |c: usize| crate::ops::parity_code_of(p[c]);
        blur.add(i % w, i / w, [code(0), code(1), code(2)]);
    }
    blur.finish();
    for (i, p) in image.pixels_mut().iter_mut().enumerate() {
        let (x, y) = (i % w, i / w);
        let m = crate::ops::soft_focus_parity_mask(
            x, y, width, height, amount, size, sharpness, centre,
        );
        crate::ops::soft_focus_parity_linear(p, blur.at(x, y), m);
    }
    Ok(())
}

/// Glow: bloom the bright parts of the photo. The source is bright-biased,
/// `h = p * Y(p)` with `Y` the Rec.709 luminance, blurred with three box passes
/// at `r = max(1, round((1 + 24 * radius) * max(W, H) / 1024))` and screened
/// over the photo. v1's screen `1 - (1 - p) * (1 - s)`, `s = intensity * blur`,
/// equals `p + (1 - p) * s`. Derived fractions clamped to `[0, 1]`: the bias
/// `Y` (so `h` stays linear in `p` rather than squaring a highlight) and the
/// headroom `1 - p` (via `p` clamped to `[0, 1]`, so a pixel already at or
/// above white gets no glow and a negative pixel gets at most v1's full
/// headroom). The bloom energy `s` is floored at 0 but not capped. The pixel
/// itself is not clamped. `intensity == 0` is a no-op.
pub fn glow(image: &mut LinearImage, intensity: f32, radius: f32) -> Result<(), LinearImageError> {
    check_all(&[("intensity", intensity), ("radius", radius)])?;
    if intensity == 0.0 {
        return Ok(());
    }
    let (w, h) = (image.width() as usize, image.height() as usize);
    let bright: Vec<[f32; 3]> = image
        .pixels()
        .iter()
        .map(|p| {
            let y = frac01(luminance([p[0], p[1], p[2]]));
            [p[0] * y, p[1] * y, p[2] * y]
        })
        .collect();
    let pixels = (1.0 + 24.0 * radius as f64) * w.max(h) as f64 / 1024.0;
    let blurred = blurred_rgb(&bright, w, h, (pixels.round() as usize).max(1));
    for (p, b) in image.pixels_mut().iter_mut().zip(&blurred) {
        for c in 0..3 {
            let s = finite_or_saturate(intensity * b[c], b[c]).max(0.0);
            let headroom = 1.0 - frac01(p[c]);
            let out = p[c] as f64 + headroom as f64 * s as f64;
            p[c] = finite_or_saturate(out as f32, p[c]);
        }
    }
    Ok(())
}

/// Deterministic monochrome film grain with v1's noise field and pixel
/// numbering: `splitmix64(seed ^ source_id ^ i * 0x9e3779b97f4a7c15)` for pixel
/// index `i`, `unit = (random >> 40) / 16777215`, and
/// `noise = (2 * unit - 1) * amount * 0.12 * midtone`, added to every channel.
/// `midtone = 0.35 + 0.65 * clamp(4 Y (1 - Y), 0, 1)`: the weight is a derived
/// fraction, so v1's own clamp is kept, which also sends `Y` outside `[0, 1]`
/// (where the product is negative) to the 0.35 floor. NaN counts as 0. The
/// pixel is not clamped. `amount == 0` is a no-op.
pub fn film_grain(
    image: &mut LinearImage,
    amount: f32,
    seed: u64,
    source_id: u64,
) -> Result<(), LinearImageError> {
    check_finite("amount", amount)?;
    if amount == 0.0 {
        return Ok(());
    }
    for (i, p) in image.pixels_mut().iter_mut().enumerate() {
        let random = splitmix64(seed ^ source_id ^ (i as u64).wrapping_mul(0x9e3779b97f4a7c15));
        let unit = ((random >> 40) as f32) / 16_777_215.0;
        let y = luminance([p[0], p[1], p[2]]);
        let shape = frac01(4.0 * y * (1.0 - y));
        let midtone = 0.35 + 0.65 * shape;
        let noise = (unit * 2.0 - 1.0) * amount * 0.12 * midtone;
        for c in p.iter_mut().take(3) {
            *c = finite_or_saturate(*c + noise, *c);
        }
    }
    Ok(())
}

/// Picasa-parity film grain (render version 5): the one parity kernel of
/// `ops::film_grain_with` with `parity` (see `ops::film_grain_parity_jmax`),
/// applied to the 8-bit code each pixel would encode to, so a version 5 render
/// writes the same bytes as version 4 for the same input. Same noise keying
/// and pixel numbering as [`film_grain`]. `amount == 0` is a no-op.
pub fn film_grain_parity(
    image: &mut LinearImage,
    amount: f32,
    seed: u64,
    source_id: u64,
) -> Result<(), LinearImageError> {
    check_finite("amount", amount)?;
    let jmax = crate::ops::film_grain_parity_jmax(amount);
    if amount == 0.0 || jmax == 0 {
        return Ok(());
    }
    for (i, p) in image.pixels_mut().iter_mut().enumerate() {
        let j = crate::ops::film_grain_parity_j(seed, source_id, i as u64, jmax);
        crate::ops::film_grain_parity_linear(p, j);
    }
    Ok(())
}

/// Manual red-eye reduction over normalised rectangles `x, y, w, h` of the
/// whole image, as v1: ellipse inscribed in each rectangle, smoothstep feather
/// over the outer 25 percent of the radius, overlapping regions take the
/// maximum mask. Inside, red becomes `lerp(r, (g + b) / 2, strength * mask *
/// redness)` with `redness = smoothstep(4, 12, r / max(g, b, 1e-6))`. Only red
/// is written. Pixels under the Rec.709 luminance floor 0.005 are skipped.
/// `redness` is a derived fraction and already saturates to `[0, 1]` through
/// `smoothstep`, so a ratio from a value above 1 or a negative one needs no
/// extra clamp (a negative ratio gives 0). `strength == 0` or no regions is a
/// no-op.
pub fn red_eye(
    image: &mut LinearImage,
    strength: f32,
    regions: &[[f32; 4]],
) -> Result<(), LinearImageError> {
    check_finite("strength", strength)?;
    for r in regions {
        check_all(&[
            ("regions", r[0]),
            ("regions", r[1]),
            ("regions", r[2]),
            ("regions", r[3]),
        ])?;
    }
    if strength == 0.0 || regions.is_empty() {
        return Ok(());
    }
    let (w, h) = (image.width() as usize, image.height() as f32);
    let wf = image.width() as f32;
    let ellipses: Vec<[f32; 4]> = regions
        .iter()
        .map(|r| {
            [
                (r[0] + r[2] * 0.5) * wf,
                (r[1] + r[3] * 0.5) * h,
                (r[2] * wf * 0.5).max(1.0e-3),
                (r[3] * h * 0.5).max(1.0e-3),
            ]
        })
        .collect();
    for (i, p) in image.pixels_mut().iter_mut().enumerate() {
        let fx = (i % w) as f32 + 0.5;
        let py = (i / w) as f32 + 0.5;
        let mut mask = 0.0f32;
        for e in &ellipses {
            let d = ((fx - e[0]) / e[2]).hypot((py - e[1]) / e[3]);
            mask = mask.max(1.0 - smoothstep(0.75, 1.0, d));
        }
        if mask == 0.0 {
            continue;
        }
        let rgb = [p[0], p[1], p[2]];
        if luminance(rgb) < 0.005 {
            continue;
        }
        let ratio = rgb[0] / rgb[1].max(rgb[2]).max(1.0e-6);
        let redness = smoothstep(4.0, 12.0, ratio);
        let t = strength * mask * redness;
        if t == 0.0 || t.is_nan() {
            continue;
        }
        let target = ((rgb[1] as f64 + rgb[2] as f64) * 0.5) as f32;
        p[0] = lerp_ch(rgb[0], target, t);
    }
    Ok(())
}

/// Render version 5 red-eye: [`red_eye`]'s regions and mask with the render
/// version 4 kernel [`crate::ops::red_eye_parity_rgb`] (redness gate 2 to 2.5,
/// all three channels to grey), so versions 4 and 5 fix the same pixels.
pub fn red_eye_parity(
    image: &mut LinearImage,
    strength: f32,
    regions: &[[f32; 4]],
) -> Result<(), LinearImageError> {
    check_finite("strength", strength)?;
    for r in regions {
        check_all(&[
            ("regions", r[0]),
            ("regions", r[1]),
            ("regions", r[2]),
            ("regions", r[3]),
        ])?;
    }
    if strength == 0.0 || regions.is_empty() {
        return Ok(());
    }
    let w = image.width() as usize;
    let ellipses =
        crate::ops::red_eye_ellipses(regions, image.width() as f32, image.height() as f32);
    for (i, p) in image.pixels_mut().iter_mut().enumerate() {
        let mask = crate::ops::red_eye_mask(&ellipses, (i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
        if mask == 0.0 {
            continue;
        }
        let rgb = [p[0], p[1], p[2]];
        let out = crate::ops::red_eye_parity_rgb(rgb, strength * mask);
        for c in 0..3 {
            p[c] = finite_or_saturate(out[c], rgb[c]);
        }
    }
    Ok(())
}

/// Infrared Film on a linear image: [`crate::ops::infrared_rgb`] per pixel.
pub fn infrared(image: &mut LinearImage, amount: f32) -> Result<(), LinearImageError> {
    check_finite("amount", amount)?;
    if amount == 0.0 {
        return Ok(());
    }
    for p in image.pixels_mut() {
        let out = infrared_rgb([p[0], p[1], p[2]], amount);
        p[..3].copy_from_slice(&out);
    }
    Ok(())
}

/// Heat Map on a linear image: [`crate::ops::heat_map_rgb`] per pixel.
pub fn heat_map(image: &mut LinearImage, amount: f32) -> Result<(), LinearImageError> {
    check_finite("amount", amount)?;
    if amount == 0.0 {
        return Ok(());
    }
    for p in image.pixels_mut() {
        let out = heat_map_rgb([p[0], p[1], p[2]], amount);
        p[..3].copy_from_slice(&out);
    }
    Ok(())
}

/// Duo-Tone on a linear image: [`crate::ops::duo_tone_rgb`] per pixel.
pub fn duo_tone(image: &mut LinearImage, amount: f32) -> Result<(), LinearImageError> {
    check_finite("amount", amount)?;
    if amount == 0.0 {
        return Ok(());
    }
    for p in image.pixels_mut() {
        let out = duo_tone_rgb([p[0], p[1], p[2]], amount);
        p[..3].copy_from_slice(&out);
    }
    Ok(())
}

/// Pencil Sketch on a linear image, the float twin of
/// [`crate::ops::pencil_sketch`]: the colour dodge of the encoded luma by its
/// inverse blurred with three box passes at [`crate::ops::sketch_radius`].
/// Alpha is not written. `amount == 0` is a no-op.
pub fn pencil_sketch(image: &mut LinearImage, amount: f32) -> Result<(), LinearImageError> {
    check_finite("amount", amount)?;
    if amount == 0.0 {
        return Ok(());
    }
    let (w, h) = (image.width() as usize, image.height() as usize);
    let plane = rgb_plane(image);
    let blurred = sketch_blur(&plane, w, h);
    for ((p, src), b) in image.pixels_mut().iter_mut().zip(&plane).zip(&blurred) {
        let out = sketch_rgb(*src, b[0], amount);
        p[..3].copy_from_slice(&out);
    }
    Ok(())
}

/// Neon on a linear image, the float twin of [`crate::ops::neon`]. Alpha is
/// not written. `amount == 0` is a no-op.
pub fn neon(image: &mut LinearImage, amount: f32) -> Result<(), LinearImageError> {
    check_finite("amount", amount)?;
    if amount == 0.0 {
        return Ok(());
    }
    let (w, h) = (image.width() as usize, image.height() as usize);
    let plane = rgb_plane(image);
    let field = sobel_field(&plane, w, h);
    for ((p, src), m) in image.pixels_mut().iter_mut().zip(&plane).zip(&field) {
        let out = neon_rgb(*src, *m, amount);
        p[..3].copy_from_slice(&out);
    }
    Ok(())
}

/// Comic Book on a linear image, the float twin of
/// [`crate::ops::comic_book`]. Alpha is not written. `amount == 0` is a no-op.
pub fn comic_book(image: &mut LinearImage, amount: f32) -> Result<(), LinearImageError> {
    check_finite("amount", amount)?;
    if amount == 0.0 {
        return Ok(());
    }
    let (w, h) = (image.width() as usize, image.height() as usize);
    let plane = rgb_plane(image);
    let field = sobel_field(&plane, w, h);
    for ((p, src), m) in image.pixels_mut().iter_mut().zip(&plane).zip(&field) {
        let out = comic_rgb(*src, *m, amount);
        p[..3].copy_from_slice(&out);
    }
    Ok(())
}

/// A [`crate::looks::LocalLook`] on a linear image, per pixel. Alpha is not
/// written. `amount == 0` is a no-op.
pub fn local_look(
    image: &mut LinearImage,
    look: crate::looks::LocalLook,
    amount: f32,
) -> Result<(), LinearImageError> {
    check_finite("amount", amount)?;
    if amount == 0.0 {
        return Ok(());
    }
    for p in image.pixels_mut() {
        let out = look.pixel([p[0], p[1], p[2]], amount);
        p[..3].copy_from_slice(&out);
    }
    Ok(())
}

/// Lomo on a linear image, the float twin of [`crate::looks::lomo`]: the
/// vignette weight reads the pixel's place in the whole frame. Alpha is not
/// written. `amount == 0` is a no-op.
pub fn lomo(image: &mut LinearImage, amount: f32) -> Result<(), LinearImageError> {
    check_finite("amount", amount)?;
    if amount == 0.0 {
        return Ok(());
    }
    let (w, h) = (image.width() as usize, image.height() as usize);
    for (i, p) in image.pixels_mut().iter_mut().enumerate() {
        let vig = crate::looks::lomo_weight(i % w, i / w, w, h);
        let out = crate::looks::lomo_rgb([p[0], p[1], p[2]], vig, amount);
        p[..3].copy_from_slice(&out);
    }
    Ok(())
}

/// A [`crate::looks::BlurLook`] on a linear image, the float twin of
/// [`crate::looks::blur_look`]. Alpha is not written. `amount == 0` is a no-op.
pub fn blur_look(
    image: &mut LinearImage,
    look: crate::looks::BlurLook,
    amount: f32,
) -> Result<(), LinearImageError> {
    check_finite("amount", amount)?;
    if amount == 0.0 {
        return Ok(());
    }
    let (w, h) = (image.width() as usize, image.height() as usize);
    let plane = rgb_plane(image);
    let radius = look.radius(image.width(), image.height()) as usize;
    let prepared: Vec<[f32; 3]> = plane.iter().map(|&p| look.prepare(p)).collect();
    let blurred = crate::looks::blur_plane(&prepared, w, h, radius);
    for (i, ((p, src), b)) in image
        .pixels_mut()
        .iter_mut()
        .zip(&plane)
        .zip(&blurred)
        .enumerate()
    {
        let out = look.pixel((i % w, i / w), (w, h), *src, *b, amount);
        p[..3].copy_from_slice(&out);
    }
    Ok(())
}

/// Focal Zoom on a linear image, the float twin of
/// [`crate::looks::focal_zoom`]. Alpha is not written. `amount == 0` is a
/// no-op.
pub fn focal_zoom(image: &mut LinearImage, amount: f32) -> Result<(), LinearImageError> {
    check_finite("amount", amount)?;
    if amount == 0.0 {
        return Ok(());
    }
    let (w, h) = (image.width() as usize, image.height() as usize);
    let plane = rgb_plane(image);
    let out = crate::looks::zoom_plane(&plane, w, h, amount);
    for (p, o) in image.pixels_mut().iter_mut().zip(&out) {
        p[..3].copy_from_slice(o);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::{self, Band};

    const PALETTE: [[f32; 4]; 5] = [
        [0.2, 0.5, 1.5, 1.0],
        [0.0001, 0.0002, 0.0003, 1.0],
        [0.4, 0.1, 0.7, 0.5],
        [0.9, 0.6, 0.3, 1.0],
        [0.05, 0.8, 0.02, 0.25],
    ];

    fn img(w: u32, h: u32) -> LinearImage {
        let px = (0..(w * h) as usize)
            .map(|i| PALETTE[(i * 2 + i / w as usize) % 5])
            .collect();
        LinearImage::from_linear_rgba(w, h, px).unwrap()
    }

    fn rgb64(p: &[f32; 4]) -> [f64; 3] {
        [p[0] as f64, p[1] as f64, p[2] as f64]
    }

    fn lum64(c: [f64; 3]) -> f64 {
        0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
    }

    fn dec64(v: u8) -> f64 {
        let x = v as f64 / 255.0;
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    }

    fn smooth64(e0: f64, e1: f64, v: f64) -> f64 {
        let t = ((v - e0) / (e1 - e0)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    /// Check RGB against `expected` and that alpha is bit-identical to `orig`.
    fn check(out: &LinearImage, orig: &LinearImage, expected: &[[f64; 3]]) {
        assert_eq!(out.pixels().len(), expected.len());
        for (i, ((o, p), e)) in out
            .pixels()
            .iter()
            .zip(orig.pixels())
            .zip(expected)
            .enumerate()
        {
            assert_eq!(o[3].to_bits(), p[3].to_bits(), "alpha {i}");
            for c in 0..3 {
                let tol = 1e-6 + 1e-5 * e[c].abs();
                assert!(
                    (o[c] as f64 - e[c]).abs() <= tol,
                    "pixel {i} ch {c}: got {} want {}",
                    o[c],
                    e[c]
                );
            }
        }
    }

    fn map_expected(
        image: &LinearImage,
        mut f: impl FnMut(usize, usize, [f64; 3]) -> [f64; 3],
    ) -> Vec<[f64; 3]> {
        let w = image.width() as usize;
        image
            .pixels()
            .iter()
            .enumerate()
            .map(|(i, p)| f(i % w, i / w, rgb64(p)))
            .collect()
    }

    fn lerp64(a: f64, b: f64, t: f64) -> f64 {
        a + (b - a) * t
    }

    /// Naive clamped box mean of radius `r` on one 2D plane, repeated 3 times.
    fn naive_blur3(plane: &[[f64; 3]], w: usize, h: usize, r: usize) -> Vec<[f64; 3]> {
        let mut cur = plane.to_vec();
        for _ in 0..3 {
            let mut next = vec![[0.0; 3]; w * h];
            for y in 0..h {
                for x in 0..w {
                    for c in 0..3 {
                        let mut s = 0.0;
                        for dy in -(r as i64)..=(r as i64) {
                            for dx in -(r as i64)..=(r as i64) {
                                let yy = (y as i64 + dy).clamp(0, h as i64 - 1) as usize;
                                let xx = (x as i64 + dx).clamp(0, w as i64 - 1) as usize;
                                s += cur[yy * w + xx][c];
                            }
                        }
                        next[y * w + x][c] = s / ((2 * r + 1) * (2 * r + 1)) as f64;
                    }
                }
            }
            cur = next;
        }
        cur
    }

    #[allow(clippy::too_many_arguments)]
    fn radial_mask(
        x: usize,
        y: usize,
        w: usize,
        h: usize,
        amount: f64,
        size: f64,
        sharp: f64,
        centre: [f64; 2],
    ) -> f64 {
        let d = (x as f64 + 0.5 - centre[0] * w as f64)
            .hypot(y as f64 + 0.5 - centre[1] * h as f64)
            / (0.5 * w.max(h) as f64);
        let delta = (0.60 * (1.0 - sharp)).max(0.02);
        amount * smooth64(size, size + delta, d)
    }

    #[test]
    fn sharpen_impulse_centre_by_hand() {
        // Red impulse 1 at the centre of 3x3 zeros: blur = (2*2/16) = 0.25,
        // out = 1 + 0.5 * (1 - 0.25) = 1.375; a neighbour left of centre has
        // blur 0.125 (1*2/16), out = 0 + 0.5 * (0 - 0.125) = -0.0625.
        let mut px = vec![[0.0, 0.0, 0.0, 1.0]; 9];
        px[4] = [1.0, 0.0, 0.0, 0.5];
        let mut im = LinearImage::from_linear_rgba(3, 3, px).unwrap();
        sharpen(&mut im, 0.5).unwrap();
        assert!((im.pixels()[4][0] - 1.375).abs() < 1e-6);
        assert!((im.pixels()[3][0] + 0.0625).abs() < 1e-6);
        assert_eq!(im.pixels()[4][3], 0.5);
    }

    #[test]
    fn sharpen_matches_naive_reference() {
        let orig = img(5, 4);
        let mut im = orig.clone();
        sharpen(&mut im, 0.8).unwrap();
        let (w, h) = (5i64, 4i64);
        let src = rgb_ref(&orig);
        let exp = map_expected(&orig, |x, y, c0| {
            let mut out = [0.0; 3];
            for ch in 0..3 {
                let mut blur = 0.0;
                for (dy, wy) in [(-1i64, 1.0), (0, 2.0), (1, 1.0)] {
                    for (dx, wx) in [(-1i64, 1.0), (0, 2.0), (1, 1.0)] {
                        let xx = (x as i64 + dx).clamp(0, w - 1);
                        let yy = (y as i64 + dy).clamp(0, h - 1);
                        blur += wx * wy * src[(yy * w + xx) as usize][ch] / 16.0;
                    }
                }
                out[ch] = c0[ch] + 0.8 * (c0[ch] - blur);
            }
            out
        });
        check(&im, &orig, &exp);
    }

    fn rgb_ref(im: &LinearImage) -> Vec<[f64; 3]> {
        im.pixels().iter().map(rgb64).collect()
    }

    #[test]
    fn filtered_bw_matches_reference() {
        let color = [200u8, 60, 30];
        let w709 = [0.2126, 0.7152, 0.0722];
        let mut wt = [0.0; 3];
        for c in 0..3 {
            wt[c] = w709[c] * (0.15 + 0.85 * dec64(color[c]));
        }
        let tot: f64 = wt.iter().sum();
        let orig = img(4, 3);
        for amount in [0.6f32, 1.0] {
            let mut im = orig.clone();
            filtered_bw(&mut im, color, amount).unwrap();
            let exp = map_expected(&orig, |_, _, c| {
                let y = (wt[0] * c[0] + wt[1] * c[1] + wt[2] * c[2]) / tot;
                [0, 1, 2].map(|k| lerp64(c[k], y, amount as f64))
            });
            check(&im, &orig, &exp);
            if amount == 1.0 {
                for p in im.pixels() {
                    assert_eq!(p[0].to_bits(), p[1].to_bits());
                    assert_eq!(p[1].to_bits(), p[2].to_bits());
                }
            }
        }
    }

    #[test]
    fn focal_bw_matches_reference() {
        let orig = img(6, 5);
        for amount in [0.8f32, 1.0] {
            let mut im = orig.clone();
            focal_bw(&mut im, amount, 0.3, 0.5, [0.4, 0.6]).unwrap();
            let exp = map_expected(&orig, |x, y, c| {
                let m = radial_mask(x, y, 6, 5, amount as f64, 0.3, 0.5, [0.4, 0.6]);
                let g = lum64(c);
                [0, 1, 2].map(|k| lerp64(c[k], g, m))
            });
            check(&im, &orig, &exp);
        }
    }

    #[test]
    fn graduated_tint_matches_reference() {
        let color = [255u8, 160, 60];
        let orig = img(4, 6);
        let mut im = orig.clone();
        graduated_tint(&mut im, color, 0.8, 0.5, 0.3, 0.5).unwrap();
        let t = color.map(dec64);
        let exp = map_expected(&orig, |_, y, c| {
            let v = (y as f64 + 0.5) / 6.0;
            let delta = (0.5f64 * 0.3).max(0.01);
            let wgt = 0.8 * smooth64(-delta, delta, 0.5 - v);
            let g = lum64(c);
            [0, 1, 2].map(|k| {
                let dark = lerp64(c[k] * t[k], g * t[k], 0.5) * (1.0 - 0.5 * 0.5);
                lerp64(c[k], dark, wgt)
            })
        });
        check(&im, &orig, &exp);
    }

    #[test]
    fn sepia_matches_reference() {
        let orig = img(5, 2);
        let mut im = orig.clone();
        sepia(&mut im, 0.7).unwrap();
        let sh = [0.035, 0.012, 0.004];
        let hi = [1.0, 0.78, 0.48];
        let exp = map_expected(&orig, |_, _, c| {
            let t = lum64(c).clamp(0.0, 1.0);
            [0, 1, 2].map(|k| lerp64(c[k], lerp64(sh[k], hi[k], t), 0.7))
        });
        check(&im, &orig, &exp);
    }

    #[test]
    fn tint_matches_reference() {
        let color = [40u8, 120, 220];
        let orig = img(5, 2);
        let mut im = orig.clone();
        tint(&mut im, color, 0.6).unwrap();
        let exp = map_expected(&orig, |_, _, c| {
            let t = lum64(c).clamp(0.0, 1.0);
            [0, 1, 2].map(|k| lerp64(c[k], lerp64(dec64(color[k]) * 0.08, 1.0, t), 0.6))
        });
        check(&im, &orig, &exp);
    }

    #[test]
    fn soft_focus_matches_reference() {
        let orig = img(100, 3);
        let mut im = orig.clone();
        soft_focus(&mut im, 0.8, 0.2, 0.5, [0.5, 0.5]).unwrap();
        // r = round(0.02 * 100) = 2.
        let blur = naive_blur3(&rgb_ref(&orig), 100, 3, 2);
        let exp = map_expected(&orig, |x, y, c| {
            let m = radial_mask(x, y, 100, 3, 0.8, 0.2, 0.5, [0.5, 0.5]);
            [0, 1, 2].map(|k| lerp64(c[k], blur[y * 100 + x][k], m))
        });
        check(&im, &orig, &exp);
    }

    #[test]
    fn glow_matches_reference() {
        let orig = img(100, 3);
        let mut im = orig.clone();
        glow(&mut im, 0.7, 1.0).unwrap();
        // r = round(25 * 100 / 1024) = 2.
        let bright: Vec<[f64; 3]> = rgb_ref(&orig)
            .iter()
            .map(|&c| {
                let y = lum64(c).clamp(0.0, 1.0);
                c.map(|v| v * y)
            })
            .collect();
        let blur = naive_blur3(&bright, 100, 3, 2);
        let exp = map_expected(&orig, |x, y, c| {
            [0, 1, 2].map(|k| {
                let s = (0.7 * blur[y * 100 + x][k]).max(0.0);
                // 1 - (1 - p)(1 - s) = p + (1 - p) s, with (1 - p) held to [0, 1].
                c[k] + (1.0 - c[k].clamp(0.0, 1.0)) * s
            })
        });
        check(&im, &orig, &exp);
    }

    fn sm64(mut v: u64) -> u64 {
        v = v.wrapping_add(0x9e3779b97f4a7c15);
        v = (v ^ (v >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        v = (v ^ (v >> 27)).wrapping_mul(0x94d049bb133111eb);
        v ^ (v >> 31)
    }

    #[test]
    fn film_grain_matches_reference() {
        let (seed, src) = (42u64, 0xabcdu64);
        let orig = img(4, 3);
        let mut im = orig.clone();
        film_grain(&mut im, 0.6, seed, src).unwrap();
        let w = 4;
        let exp = map_expected(&orig, |x, y, c| {
            let i = (y * w + x) as u64;
            let r = sm64(seed ^ src ^ i.wrapping_mul(0x9e3779b97f4a7c15));
            let unit = (r >> 40) as f64 / 16_777_215.0;
            let ly = lum64(c);
            let midtone = 0.35 + 0.65 * (4.0 * ly * (1.0 - ly)).clamp(0.0, 1.0);
            let noise = (unit * 2.0 - 1.0) * 0.6 * 0.12 * midtone;
            c.map(|v| v + noise)
        });
        check(&im, &orig, &exp);
    }

    #[test]
    fn red_eye_matches_reference() {
        let px: Vec<[f32; 4]> = (0..25)
            .map(|i| match i % 4 {
                0 => [0.8, 0.05, 0.05, 1.0],
                1 => [3.0, 0.2, 0.1, 0.5],
                2 => [0.0001, 0.00001, 0.00001, 1.0],
                _ => [0.3, 0.25, 0.2, 1.0],
            })
            .collect();
        let orig = LinearImage::from_linear_rgba(5, 5, px).unwrap();
        let regions = [[0.1f32, 0.1, 0.8, 0.8]];
        let mut im = orig.clone();
        red_eye(&mut im, 0.9, &regions).unwrap();
        let mut changed = 0;
        let exp = map_expected(&orig, |x, y, c| {
            let (cx, cy, rx, ry) = (0.5 * 5.0, 0.5 * 5.0, 0.4 * 5.0, 0.4 * 5.0);
            let d = ((x as f64 + 0.5 - cx) / rx).hypot((y as f64 + 0.5 - cy) / ry);
            let mask = 1.0 - smooth64(0.75, 1.0, d);
            let mut out = c;
            if mask > 0.0 && lum64(c) >= 0.005 {
                let ratio = c[0] / c[1].max(c[2]).max(1e-6);
                let t = 0.9 * mask * smooth64(4.0, 12.0, ratio);
                out[0] = c[0] + ((c[1] + c[2]) * 0.5 - c[0]) * t;
                if t > 0.0 {
                    changed += 1;
                }
            }
            out
        });
        assert!(changed >= 3, "reference changed too few pixels");
        check(&im, &orig, &exp);
        for (a, b) in im.pixels().iter().zip(orig.pixels()) {
            assert_eq!(a[1].to_bits(), b[1].to_bits());
            assert_eq!(a[2].to_bits(), b[2].to_bits());
        }
    }

    fn all_kernels(im: &mut LinearImage) -> Vec<Result<(), LinearImageError>> {
        vec![
            sharpen(im, 0.5),
            filtered_bw(im, [200, 60, 30], 0.5),
            focal_bw(im, 0.5, 0.3, 0.5, [0.5, 0.5]),
            graduated_tint(im, [255, 160, 60], 0.5, 0.5, 0.3, 0.5),
            sepia(im, 0.5),
            tint(im, [40, 120, 220], 0.5),
            soft_focus(im, 0.5, 0.2, 0.5, [0.5, 0.5]),
            glow(im, 0.5, 0.5),
            film_grain(im, 0.5, 7, 9),
            red_eye(im, 0.5, &[[0.0, 0.0, 1.0, 1.0]]),
        ]
    }

    #[test]
    fn extreme_inputs_stay_finite_and_alpha_is_identical() {
        let mut px = vec![[1e30f32, -1.0, 0.5, 0.5]; 12];
        px[1] = [f32::MAX, -f32::MAX, f32::MAX, 1.0];
        px[2] = [-1.0, -1.0, -1.0, 0.0];
        px[3] = [1e30, 1e30, 1e30, 0.25];
        px[5] = [30.0, 0.001, 0.001, 1.0];
        let orig = LinearImage::from_linear_rgba(4, 3, px).unwrap();
        for k in 0..10 {
            let mut im = orig.clone();
            // Run a single kernel each time.
            match k {
                0 => sharpen(&mut im, 1.5),
                1 => filtered_bw(&mut im, [255, 0, 0], 1.0),
                2 => focal_bw(&mut im, 1.0, 0.0, 1.0, [0.5, 0.5]),
                3 => graduated_tint(&mut im, [255, 255, 255], 1.0, 1.0, 0.0, 1.0),
                4 => sepia(&mut im, 1.0),
                5 => tint(&mut im, [255, 255, 255], 1.0),
                6 => soft_focus(&mut im, 1.0, 0.0, 1.0, [0.5, 0.5]),
                7 => glow(&mut im, 1.0, 1.0),
                8 => film_grain(&mut im, 1.0, 1, 2),
                _ => red_eye(&mut im, 1.0, &[[0.0, 0.0, 1.0, 1.0]]),
            }
            .unwrap();
            for (a, b) in im.pixels().iter().zip(orig.pixels()) {
                assert!(a.iter().all(|v| v.is_finite()), "kernel {k}: {a:?}");
                assert_eq!(a[3].to_bits(), b[3].to_bits(), "kernel {k} alpha");
            }
        }
    }

    #[test]
    fn identity_params_are_bit_identical() {
        let orig = img(6, 4);
        let mut im = orig.clone();
        sharpen(&mut im, 0.0).unwrap();
        filtered_bw(&mut im, [1, 2, 3], 0.0).unwrap();
        focal_bw(&mut im, 0.0, 0.3, 0.5, [0.5, 0.5]).unwrap();
        graduated_tint(&mut im, [1, 2, 3], 0.0, 0.5, 0.3, 0.5).unwrap();
        sepia(&mut im, 0.0).unwrap();
        tint(&mut im, [1, 2, 3], 0.0).unwrap();
        soft_focus(&mut im, 0.0, 0.2, 0.5, [0.5, 0.5]).unwrap();
        glow(&mut im, 0.0, 0.5).unwrap();
        film_grain(&mut im, 0.0, 1, 2).unwrap();
        red_eye(&mut im, 0.0, &[[0.0, 0.0, 1.0, 1.0]]).unwrap();
        red_eye(&mut im, 0.5, &[]).unwrap();
        for (a, b) in im.pixels().iter().zip(orig.pixels()) {
            for c in 0..4 {
                assert_eq!(a[c].to_bits(), b[c].to_bits());
            }
        }
    }

    #[test]
    fn non_finite_params_error_and_leave_pixels_untouched() {
        let orig = img(6, 4);
        const NAN: f32 = f32::NAN;
        const INF: f32 = f32::INFINITY;
        type Case = Box<dyn Fn(&mut LinearImage) -> Result<(), LinearImageError>>;
        let cases: Vec<Case> = vec![
            Box::new(|i| sharpen(i, NAN)),
            Box::new(|i| filtered_bw(i, [1, 2, 3], INF)),
            Box::new(|i| focal_bw(i, NAN, 0.3, 0.5, [0.5, 0.5])),
            Box::new(|i| focal_bw(i, 0.5, INF, 0.5, [0.5, 0.5])),
            Box::new(|i| focal_bw(i, 0.5, 0.3, NAN, [0.5, 0.5])),
            Box::new(|i| focal_bw(i, 0.5, 0.3, 0.5, [NAN, 0.5])),
            Box::new(|i| focal_bw(i, 0.5, 0.3, 0.5, [0.5, INF])),
            Box::new(|i| graduated_tint(i, [1, 2, 3], NAN, 0.5, 0.3, 0.5)),
            Box::new(|i| graduated_tint(i, [1, 2, 3], 0.5, INF, 0.3, 0.5)),
            Box::new(|i| graduated_tint(i, [1, 2, 3], 0.5, 0.5, NAN, 0.5)),
            Box::new(|i| graduated_tint(i, [1, 2, 3], 0.5, 0.5, 0.3, INF)),
            Box::new(|i| sepia(i, NAN)),
            Box::new(|i| tint(i, [1, 2, 3], INF)),
            Box::new(|i| soft_focus(i, NAN, 0.2, 0.5, [0.5, 0.5])),
            Box::new(|i| soft_focus(i, 0.5, INF, 0.5, [0.5, 0.5])),
            Box::new(|i| soft_focus(i, 0.5, 0.2, NAN, [0.5, 0.5])),
            Box::new(|i| soft_focus(i, 0.5, 0.2, 0.5, [INF, 0.5])),
            Box::new(|i| glow(i, NAN, 0.5)),
            Box::new(|i| glow(i, 0.5, INF)),
            Box::new(|i| film_grain(i, NAN, 1, 2)),
            Box::new(|i| red_eye(i, NAN, &[[0.0, 0.0, 1.0, 1.0]])),
            Box::new(|i| red_eye(i, 0.5, &[[0.0, NAN, 1.0, 1.0]])),
        ];
        for (n, case) in cases.iter().enumerate() {
            let mut im = orig.clone();
            let r = case(&mut im);
            assert!(
                matches!(r, Err(LinearImageError::NonFiniteParameter { .. })),
                "case {n}: {r:?}"
            );
            assert!(im == orig, "case {n} touched pixels");
        }
        // Keep the helper exercised.
        let mut im = orig.clone();
        assert!(all_kernels(&mut im).iter().all(|r| r.is_ok()));
    }

    // ---- v1 cross-checks: ops::<kernel> on bytes vs float kernel on
    // from_srgb8 then to_srgb8, every byte within +-1. ----

    const W: u32 = 24;
    const H: u32 = 16;

    fn varied_bytes() -> Vec<u8> {
        (0..(W * H) as usize * 4)
            .map(|i| {
                if i % 4 == 3 {
                    ((i / 4) * 13 % 256) as u8
                } else {
                    (i * 37 % 251) as u8
                }
            })
            .collect()
    }

    fn cross(
        bytes: &[u8],
        v1: impl Fn(&mut [u8]),
        v2: impl Fn(&mut LinearImage) -> Result<(), LinearImageError>,
        tol: u8,
        name: &str,
    ) {
        let mut b = bytes.to_vec();
        v1(&mut b);
        let mut im = LinearImage::from_srgb8(W, H, bytes).unwrap();
        v2(&mut im).unwrap();
        let f = im.to_srgb8();
        let mut worst = 0u8;
        for (i, (x, y)) in b.iter().zip(&f).enumerate() {
            let d = x.abs_diff(*y);
            worst = worst.max(d);
            assert!(d <= tol, "{name}: byte {i}: v1 {x} float {y}");
        }
        let _ = worst;
    }

    #[test]
    fn matches_v1_within_one_code_value() {
        let src = varied_bytes();
        let band = Band::whole(H);
        cross(
            &src,
            |b| ops::sharpen(b, W, H, 0.7),
            |i| sharpen(i, 0.7),
            1,
            "sharpen",
        );
        for a in [0.6f32, 1.0] {
            cross(
                &src,
                |b| ops::filtered_bw(b, [200, 60, 30], a),
                |i| filtered_bw(i, [200, 60, 30], a),
                1,
                "filtered_bw",
            );
        }
        cross(
            &src,
            |b| ops::focal_bw(b, W, band, 0.8, 0.3, 0.5, [0.4, 0.6]),
            |i| focal_bw(i, 0.8, 0.3, 0.5, [0.4, 0.6]),
            1,
            "focal_bw",
        );
        cross(
            &src,
            |b| ops::graduated_tint(b, W, band, [255, 160, 60], 0.8, 0.5, 0.3, 0.5),
            |i| graduated_tint(i, [255, 160, 60], 0.8, 0.5, 0.3, 0.5),
            1,
            "graduated_tint",
        );
        cross(&src, |b| ops::sepia(b, 0.7), |i| sepia(i, 0.7), 1, "sepia");
        cross(
            &src,
            |b| ops::tint(b, [40, 120, 220], 0.6),
            |i| tint(i, [40, 120, 220], 0.6),
            1,
            "tint",
        );
        cross(
            &src,
            |b| ops::soft_focus(b, W, H, 0.8, 0.2, 0.5, [0.5, 0.5]),
            |i| soft_focus(i, 0.8, 0.2, 0.5, [0.5, 0.5]),
            1,
            "soft_focus",
        );
        cross(
            &src,
            |b| ops::glow(b, W, H, 0.7, 0.5),
            |i| glow(i, 0.7, 0.5),
            1,
            "glow",
        );
        cross(
            &src,
            |b| ops::film_grain(b, W, H, 0.6, 42, 0xabc),
            |i| film_grain(i, 0.6, 42, 0xabc),
            1,
            "film_grain",
        );
        let mut red = src.clone();
        for px in red.as_chunks_mut::<12>().0 {
            px[..3].copy_from_slice(&[200, 30, 30]);
        }
        let regions = [[0.1f32, 0.1, 0.8, 0.8]];
        cross(
            &red,
            |b| ops::red_eye(b, W, band, 0.9, &regions),
            |i| red_eye(i, 0.9, &regions),
            1,
            "red_eye",
        );
    }

    /// Version 5 (float) and version 4 (byte) parity red-eye write the same
    /// bytes: one shared per-pixel kernel, alpha kept, zero strength identity.
    #[test]
    fn red_eye_parity_float_matches_the_byte_kernel() {
        let (w, h) = (61u32, 37u32);
        let mut src = Vec::with_capacity((w * h * 4) as usize);
        for i in 0..w * h {
            let (x, y) = (i % w, i / w);
            // Red from pale (r/max(g,b) under 2) to strong, over varied g, b.
            let r = 90 + (x * 165 / w) as u8;
            let g = 40 + (y * 50 / h) as u8;
            src.extend([r, g, g.wrapping_add((x % 7) as u8 * 5), (i % 251) as u8]);
        }
        let regions = [[0.05f32, 0.1, 0.6, 0.7], [0.5, 0.3, 0.45, 0.6]];
        let mut bytes = src.clone();
        ops::red_eye_with(&mut bytes, w, Band::whole(h), 1.0, &regions, true);
        assert_ne!(bytes, src);
        let mut im = LinearImage::from_srgb8(w, h, &src).unwrap();
        red_eye_parity(&mut im, 1.0, &regions).unwrap();
        assert_eq!(im.to_srgb8(), bytes, "v5 float writes the v4 bytes");
        let mut im = LinearImage::from_srgb8(w, h, &src).unwrap();
        red_eye_parity(&mut im, 0.0, &regions).unwrap();
        assert_eq!(im.to_srgb8(), src);
        assert!(red_eye_parity(&mut im, f32::NAN, &regions).is_err());
    }

    /// Version 5 (float) and version 4 (byte) parity soft focus write the same
    /// bytes, on odd dimensions too, and keep alpha; zero amount is identity.
    #[test]
    fn soft_focus_parity_float_matches_the_byte_kernel() {
        for (w, h) in [(64u32, 48u32), (61, 37), (300, 7)] {
            let mut src = Vec::with_capacity((w * h * 4) as usize);
            for i in 0..w * h {
                let c = (i % 256) as u8;
                src.extend([c, c.wrapping_mul(7), c.wrapping_mul(13), (i % 251) as u8]);
            }
            for (amount, size, sharp, centre) in [
                (1.0f32, 0.0f32, 0.0f32, [0.5f32, 0.5f32]),
                (0.6, 0.2, 0.7, [0.3, 0.6]),
                (1.0, 0.5, 1.0, [0.9, 0.1]),
            ] {
                let mut bytes = src.clone();
                ops::soft_focus_with(&mut bytes, w, h, amount, size, sharp, centre, true);
                assert_ne!(bytes, src, "{w}x{h} {amount} {size} {sharp}");
                let mut im = LinearImage::from_srgb8(w, h, &src).unwrap();
                soft_focus_parity(&mut im, amount, size, sharp, centre).unwrap();
                assert_eq!(im.to_srgb8(), bytes, "{w}x{h} {amount} {size} {sharp}");
                for (o, s) in bytes.chunks(4).zip(src.chunks(4)) {
                    assert_eq!(o[3], s[3]);
                }
            }
            let mut im = LinearImage::from_srgb8(w, h, &src).unwrap();
            soft_focus_parity(&mut im, 0.0, 0.0, 0.0, [0.5, 0.5]).unwrap();
            assert_eq!(im, LinearImage::from_srgb8(w, h, &src).unwrap());
        }
    }

    /// The Picasa-parity grain's `J` is `ceil(2.55 a)` for Picasa `a = 50 *
    /// amount`, exactly, for every whole Picasa value (the f32 epsilon guard
    /// keeps 0.4 at 51, not 52).
    #[test]
    fn film_grain_parity_jmax_is_ceil_2_55_a_exactly() {
        for (amount, want) in [
            (0.0f32, 0u32),
            (0.1, 13),
            (0.2, 26),
            (0.4, 51),
            (0.5, 64),
            (0.8, 102),
            (1.0, 128),
        ] {
            assert_eq!(ops::film_grain_parity_jmax(amount), want, "{amount}");
        }
        for a in 0u32..=50 {
            let want = (255 * a).div_ceil(100);
            assert_eq!(ops::film_grain_parity_jmax(a as f32 / 50.0), want, "a={a}");
        }
        assert_eq!(ops::film_grain_parity_jmax(-0.5), 0);
        assert_eq!(ops::film_grain_parity_jmax(f32::NAN), 0);
    }

    /// `floor(e * (255 - j) / 255)` in integers: never brighter, 0 stays 0, and
    /// `j = 0` is the identity.
    #[test]
    fn film_grain_parity_code_is_the_floor_of_the_one_sided_multiply() {
        for e in 0u32..=255 {
            for j in 0u32..=128 {
                let got = ops::film_grain_parity_code(e as u8, j);
                assert_eq!(got as u32, e * (255 - j) / 255);
                assert!(got as u32 <= e);
            }
            assert_eq!(ops::film_grain_parity_code(e as u8, 0) as u32, e);
        }
    }

    /// Version 5 (float) and version 4 (byte) parity grain write the same bytes
    /// for every 8-bit code and keep alpha.
    #[test]
    fn film_grain_parity_float_matches_the_byte_kernel_for_every_code() {
        let (w, h) = (64u32, 12u32);
        let mut src = Vec::with_capacity((w * h * 4) as usize);
        for i in 0..w * h {
            let c = (i % 256) as u8;
            src.extend([c, c.wrapping_mul(7), c.wrapping_mul(13), (i % 251) as u8]);
        }
        for amount in [0.02f32, 0.1, 0.2, 0.4, 0.5, 1.0] {
            let mut bytes = src.clone();
            ops::film_grain_with(&mut bytes, w, h, amount, 99, 0xfeed, true);
            let mut im = LinearImage::from_srgb8(w, h, &src).unwrap();
            film_grain_parity(&mut im, amount, 99, 0xfeed).unwrap();
            assert_eq!(im.to_srgb8(), bytes, "amount {amount}");
            for (o, s) in bytes.chunks(4).zip(src.chunks(4)) {
                assert_eq!(o[3], s[3]);
                assert!(o[..3].iter().zip(&s[..3]).all(|(a, b)| a <= b));
            }
        }
        let mut im = LinearImage::from_srgb8(w, h, &src).unwrap();
        film_grain_parity(&mut im, 0.0, 99, 0xfeed).unwrap();
        assert_eq!(im, LinearImage::from_srgb8(w, h, &src).unwrap());
    }
}
