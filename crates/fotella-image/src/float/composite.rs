//! Composite kernels: retouch patch and text.
//!
//! Both keep render version 1's geometry and coverage logic and differ only in
//! colour: they read and write linear light `f32` directly, with no sRGB
//! decode or encode of the image and no rounding or clamping. Coverage masks
//! are not colours and get no transfer function.

use crate::float::check_finite;
use crate::linear::{LinearImage, LinearImageError};
use crate::ops::{
    lerp3, retouch_adapt_offset, retouch_ring_width, srgb_to_linear, TextLayer, RETOUCH_MIN_FEATHER,
};

/// One clone-heal patch, in place: copy the disc of `radius` pixels around
/// `source` onto the disc around `target`, feathered into what is there.
///
/// Geometry, the frozen source box, the weight
/// `opacity * (1 - smoothstep(radius * (1 - feather), radius, d))`, the
/// [`RETOUCH_MIN_FEATHER`] floor, the premultiplied source taps and the
/// coverage logic are `ops::retouch_patch`'s, but the blend is a linear-light
/// `lerp` on the image's own `f32` values. The destination keeps its own
/// alpha. A non-finite parameter is rejected before any pixel is touched. A
/// non-positive radius or opacity, or a target wholly outside the image, is a
/// successful no-op.
pub fn retouch_patch(
    image: &mut LinearImage,
    target: [f64; 2],
    source: [f64; 2],
    radius: f64,
    feather: f32,
    opacity: f32,
) -> Result<(), LinearImageError> {
    retouch_patch_impl(image, target, source, radius, feather, opacity, false)
}

/// [`retouch_patch`] under retouch render version 2: the copied pixels are
/// shifted per channel so their mean over the target disc equals the mean of
/// the ring just outside it (see `ops::retouch_patch_adapted`), then blended.
pub fn retouch_patch_adapted(
    image: &mut LinearImage,
    target: [f64; 2],
    source: [f64; 2],
    radius: f64,
    feather: f32,
    opacity: f32,
) -> Result<(), LinearImageError> {
    retouch_patch_impl(image, target, source, radius, feather, opacity, true)
}

fn retouch_patch_impl(
    image: &mut LinearImage,
    target: [f64; 2],
    source: [f64; 2],
    radius: f64,
    feather: f32,
    opacity: f32,
    adapt: bool,
) -> Result<(), LinearImageError> {
    for (name, value) in [
        ("target_x", target[0]),
        ("target_y", target[1]),
        ("source_x", source[0]),
        ("source_y", source[1]),
        ("radius", radius),
    ] {
        if !value.is_finite() {
            return Err(LinearImageError::NonFiniteParameter {
                name,
                value: value as f32,
            });
        }
    }
    check_finite("feather", feather)?;
    check_finite("opacity", opacity)?;
    if radius <= 0.0 || opacity <= 0.0 {
        return Ok(());
    }
    let opacity = opacity.min(1.0);
    let feather = feather.clamp(RETOUCH_MIN_FEATHER, 1.0) as f64;
    let inner = radius * (1.0 - feather);
    let (w, h) = (image.width() as i64, image.height() as i64);

    let span = |c: f64, len: i64| {
        let lo = ((c - radius - 0.5).floor() as i64).max(0);
        let hi = ((c + radius - 0.5).ceil() as i64).min(len - 1);
        (lo, hi)
    };
    let (tx0, tx1) = span(target[0], w);
    let (ty0, ty1) = span(target[1], h);
    if tx0 > tx1 || ty0 > ty1 {
        return Ok(());
    }

    let reach = |c: f64, len: i64| {
        let lo = ((c - radius - 2.0).floor() as i64).max(0);
        let hi = ((c + radius + 2.0).ceil() as i64).min(len - 1);
        (lo, hi)
    };
    let (sx0, sx1) = reach(source[0], w);
    let (sy0, sy1) = reach(source[1], h);
    let frozen_w = (sx1 - sx0 + 1).max(0) as usize;
    let frozen_h = (sy1 - sy0 + 1).max(0) as usize;
    // Premultiplied linear colour and coverage per frozen pixel.
    let mut frozen = Vec::with_capacity(frozen_w * frozen_h);
    {
        let px = image.pixels();
        for y in sy0..sy0 + frozen_h as i64 {
            for x in sx0..sx0 + frozen_w as i64 {
                let p = px[(y * w + x) as usize];
                let a = p[3];
                frozen.push([p[0] * a, p[1] * a, p[2] * a, a]);
            }
        }
    }
    let tap = |x: i64, y: i64| -> Option<[f32; 4]> {
        let (fx, fy) = (x - sx0, y - sy0);
        if fx < 0 || fy < 0 || fx >= frozen_w as i64 || fy >= frozen_h as i64 {
            return None;
        }
        Some(frozen[fy as usize * frozen_w + fx as usize])
    };

    let (dx, dy) = (source[0] - target[0], source[1] - target[1]);
    let source_at = |cx: f64, cy: f64| -> Option<([f32; 3], f32)> {
        let (fx, fy) = (cx + dx - 0.5, cy + dy - 0.5);
        let (x0, y0) = (fx.floor(), fy.floor());
        let (ax, ay) = ((fx - x0) as f32, (fy - y0) as f32);
        let (x0, y0) = (x0 as i64, y0 as i64);
        let mut acc = [0.0f32; 4];
        for (tx, ty, k) in [
            (x0, y0, (1.0 - ax) * (1.0 - ay)),
            (x0 + 1, y0, ax * (1.0 - ay)),
            (x0, y0 + 1, (1.0 - ax) * ay),
            (x0 + 1, y0 + 1, ax * ay),
        ] {
            if let Some(p) = tap(tx, ty) {
                for c in 0..4 {
                    acc[c] += p[c] * k;
                }
            }
        }
        let coverage = acc[3];
        if coverage <= 0.0 {
            return None;
        }
        Some((
            [acc[0] / coverage, acc[1] / coverage, acc[2] / coverage],
            coverage,
        ))
    };

    let mut offset = [0.0f32; 3];
    if adapt {
        let (mut source_sum, mut source_n) = ([0.0f64; 3], 0u64);
        for y in ty0..=ty1 {
            for x in tx0..=tx1 {
                let (cx, cy) = (x as f64 + 0.5, y as f64 + 0.5);
                if (cx - target[0]).hypot(cy - target[1]) >= radius {
                    continue;
                }
                if let Some((src, _)) = source_at(cx, cy) {
                    for c in 0..3 {
                        source_sum[c] += src[c] as f64;
                    }
                    source_n += 1;
                }
            }
        }
        let outer = radius + retouch_ring_width(radius);
        let (rx0, rx1) = (
            ((target[0] - outer - 0.5).floor() as i64).max(0),
            ((target[0] + outer - 0.5).ceil() as i64).min(w - 1),
        );
        let (ry0, ry1) = (
            ((target[1] - outer - 0.5).floor() as i64).max(0),
            ((target[1] + outer - 0.5).ceil() as i64).min(h - 1),
        );
        let (mut ring_sum, mut ring_n) = ([0.0f64; 3], 0u64);
        let px = image.pixels();
        for y in ry0..=ry1 {
            for x in rx0..=rx1 {
                let (cx, cy) = (x as f64 + 0.5, y as f64 + 0.5);
                let dist = (cx - target[0]).hypot(cy - target[1]);
                if dist < radius || dist >= outer {
                    continue;
                }
                let p = px[(y * w + x) as usize];
                if p[3] <= 0.0 {
                    continue;
                }
                for c in 0..3 {
                    ring_sum[c] += p[c] as f64;
                }
                ring_n += 1;
            }
        }
        offset = retouch_adapt_offset(source_sum, source_n, ring_sum, ring_n);
    }

    let pixels = image.pixels_mut();
    for y in ty0..=ty1 {
        for x in tx0..=tx1 {
            let (cx, cy) = (x as f64 + 0.5, y as f64 + 0.5);
            let dist = ((cx - target[0]).powi(2) + (cy - target[1]).powi(2)).sqrt();
            if dist >= radius {
                continue;
            }
            let t = ((dist - inner) / (radius - inner)).clamp(0.0, 1.0);
            let weight = opacity * (1.0 - (t * t * (3.0 - 2.0 * t)) as f32);
            if weight <= 0.0 {
                continue;
            }
            let Some((mut src, coverage)) = source_at(cx, cy) else {
                continue;
            };
            if adapt {
                for c in 0..3 {
                    src[c] = (src[c] + offset[c]).max(0.0);
                }
            }
            let mix = weight * coverage.min(1.0);
            let px = &mut pixels[(y * w + x) as usize];
            let out = lerp3([px[0], px[1], px[2]], src, mix);
            px[0] = out[0];
            px[1] = out[1];
            px[2] = out[2];
        }
    }
    Ok(())
}

/// Composite a [`TextLayer`] over the whole image: the outline first, then the
/// fill over it. The turned-layer bilinear coverage sampling and the
/// destination bounding-box clipping are `ops::composite_text`'s.
///
/// The ARGB colours' RGB bytes are decoded to linear light once with the sRGB
/// transfer; the straight-alpha "over" runs in linear light, premultiplied:
/// `out_a = a + da (1 - a)` and
/// `out_rgb = (col a + dst da (1 - a)) / out_a`. Nothing is rounded or
/// clamped. Like the byte kernel this can raise alpha, so text drawn over the
/// transparent corners a straighten leaves stays visible.
pub fn composite_text(image: &mut LinearImage, layer: &TextLayer) {
    let (width, height) = (image.width(), image.height());
    let (lw, lh) = (layer.width as usize, layer.height as usize);
    if lw == 0 || lh == 0 || layer.fill.len() != lw * lh {
        return;
    }
    let has_outline = layer.outline.len() == lw * lh;
    let (sin, cos) = layer.rotation.sin_cos();
    let corners = [
        (0.0, 0.0),
        (lw as f32, 0.0),
        (0.0, lh as f32),
        (lw as f32, lh as f32),
    ];
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for (cx, cy) in corners {
        let (rx, ry) = (cx - layer.origin[0], cy - layer.origin[1]);
        let dx = rx * cos - ry * sin + layer.anchor[0];
        let dy = rx * sin + ry * cos + layer.anchor[1];
        x0 = x0.min(dx);
        y0 = y0.min(dy);
        x1 = x1.max(dx);
        y1 = y1.max(dy);
    }
    if !(x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite()) {
        return;
    }
    let xs = (x0.floor().max(0.0) as usize)..(x1.ceil().min(width as f32).max(0.0) as usize);
    let ys = (y0.floor().max(0.0) as usize)..(y1.ceil().min(height as f32).max(0.0) as usize);
    let sample = |mask: &[u8], u: f32, v: f32| -> f32 {
        if u <= -1.0 || v <= -1.0 || u >= lw as f32 || v >= lh as f32 {
            return 0.0;
        }
        let (fx, fy) = (u.floor(), v.floor());
        let (tx, ty) = (u - fx, v - fy);
        let at = |x: f32, y: f32| -> f32 {
            if x < 0.0 || y < 0.0 || x >= lw as f32 || y >= lh as f32 {
                0.0
            } else {
                f32::from(mask[y as usize * lw + x as usize])
            }
        };
        let top = at(fx, fy) * (1.0 - tx) + at(fx + 1.0, fy) * tx;
        let bottom = at(fx, fy + 1.0) * (1.0 - tx) + at(fx + 1.0, fy + 1.0) * tx;
        (top * (1.0 - ty) + bottom * ty) / 255.0
    };
    let argb = |c: u32| {
        [
            srgb_to_linear(((c >> 16) & 0xFF) as u8),
            srgb_to_linear(((c >> 8) & 0xFF) as u8),
            srgb_to_linear((c & 0xFF) as u8),
            ((c >> 24) & 0xFF) as f32 / 255.0,
        ]
    };
    let (fill, outline) = (argb(layer.fill_argb), argb(layer.outline_argb));
    let over = |px: &mut [f32; 4], colour: [f32; 4], coverage: f32| {
        let a = colour[3] * coverage;
        if a <= 0.0 {
            return;
        }
        let da = px[3];
        let out_a = a + da * (1.0 - a);
        if out_a <= 0.0 {
            return;
        }
        for c in 0..3 {
            px[c] = (colour[c] * a + px[c] * da * (1.0 - a)) / out_a;
        }
        px[3] = out_a.min(1.0);
    };
    let w = width as usize;
    let pixels = image.pixels_mut();
    for y in ys {
        for x in xs.clone() {
            let (rx, ry) = (
                x as f32 + 0.5 - layer.anchor[0],
                y as f32 + 0.5 - layer.anchor[1],
            );
            let u = rx * cos + ry * sin + layer.origin[0] - 0.5;
            let v = -rx * sin + ry * cos + layer.origin[1] - 0.5;
            let px = &mut pixels[y * w + x];
            if has_outline {
                over(px, outline, sample(layer.outline, u, v));
            }
            over(px, fill, sample(layer.fill, u, v));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uniform(w: u32, h: u32, px: [f32; 4]) -> LinearImage {
        LinearImage::from_linear_rgba(w, h, vec![px; (w * h) as usize]).unwrap()
    }

    fn at(img: &LinearImage, x: u32, y: u32) -> [f32; 4] {
        img.pixels()[(y * img.width() + x) as usize]
    }

    /// Image of `w` by `h` where the left half (x < split) is `a` and the
    /// rest is `b`.
    fn halves(w: u32, h: u32, split: u32, a: [f32; 4], b: [f32; 4]) -> LinearImage {
        let mut px = Vec::new();
        for _ in 0..h {
            for x in 0..w {
                px.push(if x < split { a } else { b });
            }
        }
        LinearImage::from_linear_rgba(w, h, px).unwrap()
    }

    #[test]
    fn retouch_centre_pixel_is_exact_lerp_and_outside_untouched() {
        // 20x10. Target region around x=15 is dst colour; source region
        // around x=5 is src colour. Offset dx = -10, dy = 0, so the source
        // read lands on pixel centres (no fractional interpolation).
        let dst = [0.2f32, 0.4, 0.8, 1.0];
        let src = [0.6f32, 0.0, 0.2, 1.0];
        let mut img = halves(20, 10, 10, src, dst);
        let before = img.clone();
        // Target centre (15.5, 5.5): pixel (15,5) has dist 0, weight=opacity.
        retouch_patch(&mut img, [15.5, 5.5], [5.5, 5.5], 3.0, 0.5, 0.5).unwrap();
        let got = at(&img, 15, 5);
        for k in 0..3 {
            // lerp(dst, src, 0.5) written out.
            let want = dst[k] + (src[k] - dst[k]) * 0.5;
            assert!((got[k] - want).abs() < 1e-6, "ch {k}: {} vs {want}", got[k]);
        }
        assert_eq!(got[3], 1.0);
        // Outside the radius (distance from (15.5,5.5) >= 3): unchanged.
        for y in 0..10u32 {
            for x in 0..20u32 {
                let d = ((x as f64 + 0.5 - 15.5).powi(2) + (y as f64 + 0.5 - 5.5).powi(2)).sqrt();
                if d >= 3.0 {
                    assert_eq!(at(&img, x, y), at(&before, x, y), "({x},{y})");
                }
            }
        }
        // Alpha is bit-identical everywhere.
        for (a, b) in img.pixels().iter().zip(before.pixels()) {
            assert_eq!(a[3].to_bits(), b[3].to_bits());
            assert!(a.iter().all(|v| v.is_finite()));
        }
    }

    #[test]
    fn retouch_full_opacity_centre_equals_source() {
        let dst = [0.2f32, 0.4, 0.8, 1.0];
        let src = [0.6f32, 0.0, 0.2, 1.0];
        let mut img = halves(20, 10, 10, src, dst);
        retouch_patch(&mut img, [15.5, 5.5], [5.5, 5.5], 3.0, 0.3, 1.0).unwrap();
        let got = at(&img, 15, 5);
        for k in 0..3 {
            assert!((got[k] - src[k]).abs() < 1e-6);
        }
    }

    #[test]
    fn retouch_transparent_source_contributes_nothing() {
        let dst = [0.2f32, 0.4, 0.8, 1.0];
        let clear = [0.0f32, 0.0, 0.0, 0.0];
        let mut img = halves(20, 10, 10, clear, dst);
        let before = img.clone();
        retouch_patch(&mut img, [15.5, 5.5], [5.5, 5.5], 3.0, 0.5, 1.0).unwrap();
        assert_eq!(img, before);
    }

    #[test]
    fn retouch_degenerate_finite_params_are_no_ops() {
        let mut img = halves(8, 8, 4, [1.0, 0.0, 0.0, 1.0], [0.0, 0.0, 1.0, 1.0]);
        let before = img.clone();
        retouch_patch(&mut img, [6.0, 4.0], [2.0, 4.0], 0.0, 0.5, 1.0).unwrap();
        retouch_patch(&mut img, [6.0, 4.0], [2.0, 4.0], 2.0, 0.5, 0.0).unwrap();
        retouch_patch(&mut img, [100.0, 100.0], [2.0, 4.0], 2.0, 0.5, 1.0).unwrap();
        assert_eq!(img, before);
    }

    #[test]
    fn retouch_non_finite_params_error_and_leave_pixels_untouched() {
        type Case = Box<dyn Fn(&mut LinearImage) -> Result<(), LinearImageError>>;
        let cases: Vec<Case> = vec![
            Box::new(|i| retouch_patch(i, [6.0, 4.0], [2.0, 4.0], f64::NAN, 0.5, 1.0)),
            Box::new(|i| retouch_patch(i, [6.0, 4.0], [2.0, 4.0], 2.0, f32::NAN, 1.0)),
            Box::new(|i| retouch_patch(i, [6.0, 4.0], [2.0, 4.0], 2.0, 0.5, f32::NAN)),
            Box::new(|i| retouch_patch(i, [f64::NAN, 4.0], [2.0, 4.0], 2.0, 0.5, 1.0)),
            Box::new(|i| retouch_patch(i, [6.0, 4.0], [f64::INFINITY, 4.0], 2.0, 0.5, 1.0)),
        ];
        let original = halves(8, 8, 4, [1.0, 0.0, 0.0, 1.0], [0.0, 0.0, 1.0, 1.0]);
        for (case_index, case) in cases.iter().enumerate() {
            let mut image = original.clone();
            let result = case(&mut image);
            assert!(
                matches!(result, Err(LinearImageError::NonFiniteParameter { .. })),
                "case {case_index}: {result:?}"
            );
            assert_eq!(image, original, "case {case_index} changed the image");
        }
    }

    #[test]
    fn retouch_matches_v1_bytes_within_one() {
        let (w, h) = (24u32, 16u32);
        let mut bytes = Vec::new();
        for y in 0..h {
            for x in 0..w {
                bytes.extend_from_slice(&[
                    (x * 10) as u8,
                    (y * 14) as u8,
                    ((x * 7 + y * 5) % 256) as u8,
                    255,
                ]);
            }
        }
        let img0 = LinearImage::from_srgb8(w, h, &bytes).unwrap();
        for &(t, s, r, f, o) in &[
            ([16.3, 8.2], [6.7, 7.9], 4.5, 0.4f32, 0.8f32),
            ([12.0, 8.0], [10.0, 8.0], 5.0, 0.25, 1.0),
            ([3.0, 3.0], [14.5, 11.5], 6.0, 0.1, 0.6),
        ] {
            let mut v1 = bytes.clone();
            crate::ops::retouch_patch(&mut v1, w, h, t, s, r, f, o);
            let mut img = img0.clone();
            retouch_patch(&mut img, t, s, r, f, o).unwrap();
            let out = img.to_srgb8();
            assert_eq!(out.len(), v1.len());
            for (i, (a, b)) in out.iter().zip(&v1).enumerate() {
                assert!(a.abs_diff(*b) <= 1, "byte {i}: float {a} vs v1 {b}");
            }
        }
    }

    fn layer<'a>(fill: &'a [u8], fill_argb: u32) -> TextLayer<'a> {
        TextLayer {
            width: 1,
            height: 1,
            fill,
            outline: &[],
            origin: [0.0, 0.0],
            anchor: [0.0, 0.0],
            rotation: 0.0,
            fill_argb,
            outline_argb: 0,
        }
    }

    /// sRGB byte to linear, written independently (f64).
    fn lin(b: u8) -> f64 {
        let x = b as f64 / 255.0;
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    }

    #[test]
    fn text_opaque_fill_over_opaque_is_fill_colour() {
        let mut img = uniform(1, 1, [0.3, 0.6, 0.9, 1.0]);
        // ARGB: a=255, r=200, g=100, b=50.
        composite_text(&mut img, &layer(&[255], 0xFFC8_6432));
        let got = at(&img, 0, 0);
        let want = [lin(200), lin(100), lin(50)];
        for k in 0..3 {
            assert!((got[k] as f64 - want[k]).abs() < 1e-6, "ch {k}");
        }
        assert_eq!(got[3], 1.0);
    }

    #[test]
    fn text_half_alpha_fill_blends_in_linear_light() {
        let dst = [0.3f32, 0.6, 0.9, 1.0];
        let mut img = uniform(1, 1, dst);
        // Fill alpha 128 -> a = 128/255, full coverage.
        composite_text(&mut img, &layer(&[255], 0x80C8_6432));
        let a = 128.0f64 / 255.0;
        let fill = [lin(200), lin(100), lin(50)];
        let got = at(&img, 0, 0);
        for k in 0..3 {
            // da = 1: out = fill*a + dst*(1-a).
            let want = fill[k] * a + dst[k] as f64 * (1.0 - a);
            assert!((got[k] as f64 - want).abs() < 1e-6, "ch {k}");
        }
        assert!((got[3] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn text_over_transparent_raises_alpha_and_keeps_fill_colour() {
        let mut img = uniform(1, 1, [0.0, 0.0, 0.0, 0.0]);
        composite_text(&mut img, &layer(&[255], 0x80C8_6432));
        let a = 128.0f64 / 255.0;
        let got = at(&img, 0, 0);
        // da = 0: out_a = a, out_rgb = col*a/a = col.
        assert!((got[3] as f64 - a).abs() < 1e-6);
        let fill = [lin(200), lin(100), lin(50)];
        for k in 0..3 {
            assert!((got[k] as f64 - fill[k]).abs() < 1e-6, "ch {k}");
        }
    }

    #[test]
    fn text_half_coverage_scales_alpha_and_zero_coverage_is_untouched() {
        // Coverage byte 0 draws nothing.
        let mut img = uniform(1, 1, [0.3, 0.6, 0.9, 1.0]);
        let before = img.clone();
        composite_text(&mut img, &layer(&[0], 0xFFFF_FFFF));
        assert_eq!(img, before);
        // Coverage 51/255 = 0.2 with an opaque white fill over black.
        let mut img = uniform(1, 1, [0.0, 0.0, 0.0, 1.0]);
        composite_text(&mut img, &layer(&[51], 0xFFFF_FFFF));
        let got = at(&img, 0, 0);
        for c in &got[..3] {
            assert!((*c as f64 - 0.2).abs() < 1e-6);
        }
    }

    #[test]
    fn text_outline_is_drawn_before_fill() {
        // 1x1 layer, outline opaque red, fill 50% green, both full coverage.
        let mut img = uniform(1, 1, [0.0, 0.0, 0.0, 1.0]);
        let l = TextLayer {
            width: 1,
            height: 1,
            fill: &[255],
            outline: &[255],
            origin: [0.0, 0.0],
            anchor: [0.0, 0.0],
            rotation: 0.0,
            fill_argb: 0x8000_FF00,
            outline_argb: 0xFFFF_0000,
        };
        composite_text(&mut img, &l);
        let a = 128.0f64 / 255.0;
        let got = at(&img, 0, 0);
        // After outline: (1, 0, 0). After fill: green*a + red*(1-a).
        assert!((got[0] as f64 - (1.0 - a)).abs() < 1e-6);
        assert!((got[1] as f64 - a).abs() < 1e-6);
        assert!(got[2].abs() < 1e-6);
        assert!(got.iter().all(|v| v.is_finite()));
    }
}
