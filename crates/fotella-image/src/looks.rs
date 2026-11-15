//! Picasa tab 4 and tab 5 looks that are colour curves or blurred blends:
//! Boost, Cross Process, 1960's (colour part only), Lomo-ish, Holga-ish,
//! HDR-ish, Orton-ish, Soften and Focal Zoom.
//!
//! Each takes an `amount` in `[0, 1]` that blends the look over the photo in
//! linear light; zero is an exact no-op and one is the tile. The arguments of
//! Picasa's own filter lines are not decoded, so every look is a
//! reconstruction from the effect's description, with no Picasa pixel
//! reference (parity unverified). The byte (render version 1), float and
//! tiled kernels all call the per-pixel functions here, so they agree.

use crate::ops::{
    box_blur, decode_unit, enc_unit, finite_rgb, lerp3, linear_plane, linear_to_srgb,
    map_linear_rgb, smoothstep, stylise_buf_ok, vignette_weight, Band,
};

fn enc3(rgb: [f32; 3]) -> [f32; 3] {
    finite_rgb(rgb).map(enc_unit)
}

fn dec3(e: [f32; 3]) -> [f32; 3] {
    e.map(|v| decode_unit(v.clamp(0.0, 1.0)))
}

fn luma_e(e: [f32; 3]) -> f32 {
    0.2126 * e[0] + 0.7152 * e[1] + 0.0722 * e[2]
}

fn saturate_e(e: [f32; 3], factor: f32) -> [f32; 3] {
    let l = luma_e(e);
    e.map(|v| l + (v - l) * factor)
}

fn contrast_e(e: [f32; 3], factor: f32) -> [f32; 3] {
    e.map(|v| 0.5 + (v - 0.5) * factor)
}

/// Blend the encoded look `e` over the linear pixel `rgb` by `amount`.
fn finish(rgb: [f32; 3], e: [f32; 3], amount: f32) -> [f32; 3] {
    lerp3(finite_rgb(rgb), dec3(e), amount)
}

/// The pixel-local looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalLook {
    /// Boost: more contrast and more saturation.
    Boost,
    /// Cross Process: a steep S-curve on red, a gentler one on green, and a
    /// flattened curve on blue that lifts its shadows and caps its highlights.
    CrossProcess,
    /// 1960's colour part: faded, warm, lower contrast.
    Sixties,
}

fn s_curve(x: f32, t: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    let s = x * x * (3.0 - 2.0 * x);
    x + (s - x) * t
}

impl LocalLook {
    /// The look on one linear pixel, blended in by `amount`.
    pub(crate) fn pixel(self, rgb: [f32; 3], amount: f32) -> [f32; 3] {
        let e = enc3(rgb);
        let out = match self {
            LocalLook::Boost => contrast_e(saturate_e(e, 1.6), 1.3),
            LocalLook::CrossProcess => [
                s_curve(e[0], 1.0),
                s_curve(e[1], 0.6) + 0.02,
                0.12 + 0.76 * e[2],
            ],
            LocalLook::Sixties => {
                let f = contrast_e(saturate_e(e, 0.8), 0.8);
                [
                    f[0] * 0.88 + 0.13,
                    f[1] * 0.88 + 0.085,
                    f[2] * 0.88 * 0.8 + 0.05,
                ]
            }
        };
        finish(rgb, out, amount)
    }
}

/// A [`LocalLook`] on RGBA8 bytes. Zero `amount` is an exact no-op.
pub fn local_look(buf: &mut [u8], look: LocalLook, amount: f32) {
    if amount == 0.0 {
        return;
    }
    map_linear_rgb(buf, |rgb| look.pixel(rgb, amount));
}

/// The vignette weight Lomo darkens by, at pixel `(x, y)` of a `width` by
/// `height` frame: [`vignette_weight`] at full amount.
pub(crate) fn lomo_weight(x: usize, y: usize, width: usize, height: usize) -> f32 {
    vignette_weight(x, y, width, height, 1.0, 0.1)
}

/// Lomo on one linear pixel given its vignette weight `vig`: raised contrast
/// and saturation, then a dark vignette.
pub(crate) fn lomo_rgb(rgb: [f32; 3], vig: f32, amount: f32) -> [f32; 3] {
    let e = contrast_e(saturate_e(enc3(rgb), 1.7), 1.3);
    let keep = 1.0 - 0.95 * vig;
    finish(rgb, e.map(|v| v.clamp(0.0, 1.0) * keep), amount)
}

/// Lomo on RGBA8 bytes. Position comes from `band` alone, so any split into
/// row bands gives identical bytes. Zero `amount` is an exact no-op.
pub fn lomo(buf: &mut [u8], width: u32, band: Band, amount: f32) {
    if amount == 0.0 || width == 0 || band.full_height == 0 {
        return;
    }
    let row_len = width as usize * 4;
    if buf.is_empty() || !buf.len().is_multiple_of(row_len) {
        return;
    }
    let rows = buf.len() / row_len;
    if band.top as usize + rows > band.full_height as usize {
        return;
    }
    let (w, fh) = (width as usize, band.full_height as usize);
    for (r, row) in buf.chunks_exact_mut(row_len).enumerate() {
        let y = band.top as usize + r;
        for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let rgb = [
                crate::ops::srgb_to_linear(px[0]),
                crate::ops::srgb_to_linear(px[1]),
                crate::ops::srgb_to_linear(px[2]),
            ];
            let out = lomo_rgb(rgb, lomo_weight(x, y, w, fh), amount);
            for c in 0..3 {
                px[c] = linear_to_srgb(out[c]);
            }
        }
    }
}

/// The looks that blend the photo with a three-pass box blur of itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlurLook {
    /// Soften: blend toward the blurred copy.
    Soften,
    /// Orton: screen a brightened blurred copy over the photo, a dreamy glow.
    Orton,
    /// HDR: an unsharp mask with a large radius, local contrast.
    Hdr,
    /// Holga: blur toward the edges, a colour shift and a strong vignette.
    Holga,
}

/// The weights Holga uses at pixel `(x, y)`: the blur mask, rising from the
/// middle to the corners, and the vignette weight.
pub(crate) fn holga_weights(x: usize, y: usize, width: usize, height: usize) -> (f32, f32) {
    let (hw, hh) = (0.5 * width as f32, 0.5 * height as f32);
    let d = (x as f32 + 0.5 - hw).hypot(y as f32 + 0.5 - hh) / hw.hypot(hh);
    (
        smoothstep(0.35, 1.0, d),
        vignette_weight(x, y, width, height, 1.0, 0.1),
    )
}

impl BlurLook {
    /// Box radius of the blur on a `width` by `height` frame: a fixed share of
    /// the long side, so a preview proxy and the export agree.
    pub fn radius(self, width: u32, height: u32) -> u32 {
        let (share, least) = match self {
            BlurLook::Soften => (0.012, 2),
            BlurLook::Orton => (0.03, 2),
            BlurLook::Hdr => (0.06, 3),
            BlurLook::Holga => (0.02, 2),
        };
        ((share * f64::from(width.max(height))).round() as u32).max(least)
    }

    /// Whether the blur runs on the encoded pixels rather than the linear
    /// ones. HDR does, so its unsharp mask works about the local mean of the
    /// encoded picture and the picture's mean holds.
    pub fn blurs_encoded(self) -> bool {
        self == BlurLook::Hdr
    }

    /// A pixel as the blur reads it: encoded and clamped for HDR, else as is.
    pub(crate) fn prepare(self, rgb: [f32; 3]) -> [f32; 3] {
        if self.blurs_encoded() {
            enc3(rgb)
        } else {
            rgb
        }
    }

    /// The look on the linear pixel `src` at `(x, y)` of a `width` by `height`
    /// frame, given the blurred copy's pixel `blur` (as [`BlurLook::prepare`]
    /// made it before the blur).
    pub(crate) fn pixel(
        self,
        pos: (usize, usize),
        size: (usize, usize),
        src: [f32; 3],
        blur: [f32; 3],
        amount: f32,
    ) -> [f32; 3] {
        let es = enc3(src);
        let eb = if self.blurs_encoded() {
            blur
        } else {
            enc3(blur)
        };
        let mix = |a: [f32; 3], b: [f32; 3], t: f32| lerp3(a, b, t);
        let out = match self {
            BlurLook::Soften => mix(es, eb, 0.7),
            BlurLook::Orton => {
                let glow = eb.map(|v| (v * 1.3).min(1.0));
                let screen = [0, 1, 2].map(|c| 1.0 - (1.0 - es[c]) * (1.0 - glow[c]));
                mix(es, screen, 0.6)
            }
            BlurLook::Hdr => {
                // Full strength in the midtones, none at black and white, so
                // the boost does not clip and the mean holds.
                let l = 2.0 * luma_e(es) - 1.0;
                let k = 1.2 * (1.0 - l * l);
                [0, 1, 2].map(|c| es[c] + k * (es[c] - eb[c]))
            }
            BlurLook::Holga => {
                let (mask, vig) = holga_weights(pos.0, pos.1, size.0, size.1);
                let m = mix(es, eb, mask);
                let keep = 1.0 - 0.95 * vig;
                [
                    (m[0] * 1.05 + 0.01) * keep,
                    (m[1] * 1.02) * keep,
                    (m[2] * 0.92) * keep,
                ]
            }
        };
        finish(src, out.map(|v| v.clamp(0.0, 1.0)), amount)
    }
}

/// A [`BlurLook`] on RGBA8 bytes: a neighbourhood op that reads the blurred
/// copy across rows, so a whole-buffer pass, never banded. Zero `amount` is
/// an exact no-op.
pub fn blur_look(buf: &mut [u8], width: u32, height: u32, look: BlurLook, amount: f32) {
    if amount == 0.0 || !stylise_buf_ok(buf, width, height) {
        return;
    }
    let (w, h) = (width as usize, height as usize);
    let plane = linear_plane(buf);
    let prepared: Vec<[f32; 3]> = plane.iter().map(|&p| look.prepare(p)).collect();
    let blurred = blur_plane(&prepared, w, h, look.radius(width, height) as usize);
    for (i, ((px, p), b)) in buf
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(&plane)
        .zip(&blurred)
        .enumerate()
    {
        let out = look.pixel((i % w, i / w), (w, h), *p, *b, amount);
        for c in 0..3 {
            px[c] = linear_to_srgb(out[c]);
        }
    }
}

/// Three box passes of `radius` over a linear RGB plane.
pub(crate) fn blur_plane(plane: &[[f32; 3]], w: usize, h: usize, radius: usize) -> Vec<[f32; 3]> {
    let mut out = plane.to_vec();
    let mut scratch = vec![[0.0f32; 3]; w * h];
    for _ in 0..3 {
        box_blur(&mut out, w, h, radius, &mut scratch);
    }
    out
}

/// Largest share of the distance to the centre a Focal Zoom sample travels.
pub const ZOOM_MAX: f32 = 0.10;
const ZOOM_STEPS: usize = 12;

/// How far, in pixels, a Focal Zoom sample can lie from its pixel on a
/// `width` by `height` frame: the halo a tiled pass needs. Zero at zero
/// `amount`.
pub fn zoom_reach(width: u32, height: u32, amount: f32) -> u32 {
    if amount == 0.0 {
        return 0;
    }
    let half_diagonal = (0.5 * width as f32).hypot(0.5 * height as f32);
    (ZOOM_MAX * amount.clamp(0.0, 1.0) * half_diagonal).ceil() as u32 + 1
}

/// Focal Zoom at pixel `(x, y)` of a `width` by `height` frame: a radial zoom
/// blur about the centre `(0.5, 0.5)`. The pixel is the mean of
/// [`ZOOM_STEPS`] samples taken along the line toward the centre, the farthest
/// `ZOOM_MAX * amount * m` of the way there, with `m = smoothstep(0.35, 0.90,
/// d)` and `d` the distance from the centre over half the long side, so the
/// middle stays sharp. `fetch(x, y)` reads the linear pixel at an in-frame
/// position.
pub(crate) fn zoom_blur_rgb(
    fetch: impl Fn(usize, usize) -> [f32; 3],
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    amount: f32,
) -> [f32; 3] {
    let (cx, cy) = (0.5 * width as f32, 0.5 * height as f32);
    let (px, py) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
    let d = px.hypot(py) / (0.5 * width.max(height) as f32);
    let s = ZOOM_MAX * amount * smoothstep(0.35, 0.90, d);
    if s == 0.0 {
        return fetch(x, y);
    }
    let mut sum = [0.0f32; 3];
    for k in 0..ZOOM_STEPS {
        let scale = 1.0 - s * (k as f32 / (ZOOM_STEPS - 1) as f32);
        let sx = (cx + px * scale - 0.5)
            .round()
            .clamp(0.0, (width - 1) as f32) as usize;
        let sy = (cy + py * scale - 0.5)
            .round()
            .clamp(0.0, (height - 1) as f32) as usize;
        let p = fetch(sx, sy);
        for c in 0..3 {
            sum[c] += p[c];
        }
    }
    sum.map(|v| v / ZOOM_STEPS as f32)
}

/// Focal Zoom over a linear RGB plane: the plane the zoom blur reads, copied
/// before it is written.
pub(crate) fn zoom_plane(plane: &[[f32; 3]], w: usize, h: usize, amount: f32) -> Vec<[f32; 3]> {
    (0..w * h)
        .map(|i| zoom_blur_rgb(|x, y| plane[y * w + x], i % w, i / w, w, h, amount))
        .collect()
}

/// Focal Zoom on RGBA8 bytes: a whole-buffer pass, never banded. Zero
/// `amount` is an exact no-op.
pub fn focal_zoom(buf: &mut [u8], width: u32, height: u32, amount: f32) {
    if amount == 0.0 || !stylise_buf_ok(buf, width, height) {
        return;
    }
    let plane = linear_plane(buf);
    let out = zoom_plane(&plane, width as usize, height as usize, amount);
    for (px, o) in buf.as_chunks_mut::<4>().0.iter_mut().zip(&out) {
        for c in 0..3 {
            px[c] = linear_to_srgb(o[c]);
        }
    }
}
