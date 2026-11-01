//! Pure RGBA8 image operations used by the non-destructive edit renderer.
//!
//! The kernels in this crate decode sRGB to linear-light sRGB before doing
//! their maths, then encode back to sRGB. That describes this crate, not the
//! whole render path: the older exposure, contrast, white-balance and
//! saturation kernels in `fotella-edit/src/render.rs` work on gamma-encoded
//! bytes instead. Colour temperature and neutral balance convert linear sRGB
//! through CIE XYZ and Bradford LMS. Alpha is always copied unchanged. Every
//! neutral parameter has an explicit early return, which makes a neutral
//! operation byte-exact rather than relying on a floating-point round trip to
//! happen to reproduce the input. The one exception to the alpha rule is
//! [`composite_text`], which draws over the image and may raise alpha.

/// Bradford LMS gains for a neutral-colour correction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NeutralBalance {
    /// Long-cone gain.
    pub l: f32,
    /// Medium-cone gain.
    pub m: f32,
    /// Short-cone gain.
    pub s: f32,
}

impl NeutralBalance {
    /// No colour correction.
    pub const IDENTITY: Self = Self {
        l: 1.0,
        m: 1.0,
        s: 1.0,
    };

    /// Whether all three Bradford gains are exactly neutral.
    pub fn is_identity(self) -> bool {
        self == Self::IDENTITY
    }
}

/// Where a buffer of whole rows sits in the image it was cut from. Bands are
/// always whole rows, so the buffer's width is the full image width; `top` is
/// the buffer's first row in the whole image and `full_height` the whole
/// image's height. Spatial kernels read position from this, never from the
/// buffer's own row count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Band {
    /// The buffer's first row, counted in the whole image.
    pub top: u32,
    /// The whole image's height in rows.
    pub full_height: u32,
}

impl Band {
    /// A buffer that is the whole image.
    pub fn whole(height: u32) -> Self {
        Self {
            top: 0,
            full_height: height,
        }
    }
}

/// Lift shadows and midtones while progressively protecting highlights.
/// `amount` is expected in `[0, 1]`; zero is an exact no-op. Linear-light, with
/// Rec.709 luminance; pixel-local.
pub fn fill_light(buf: &mut [u8], amount: f32) {
    if amount == 0.0 {
        return;
    }
    map_linear_rgb(buf, |rgb| fill_light_rgb(rgb, amount));
}

/// Per-pixel fill light on linear RGB; the body of [`fill_light`].
pub(crate) fn fill_light_rgb(rgb: [f32; 3], amount: f32) -> [f32; 3] {
    let y = luminance(rgb);
    let target = y + amount * 0.65 * y.sqrt() * (1.0 - y);
    scale_luminance(rgb, y, target)
}

/// Adjust the bright end. `amount` is expected in `[-1, 1]`; positive values
/// raise highlights and negative values lower them. Zero is an exact no-op.
/// Linear-light, with Rec.709 luminance; pixel-local.
pub fn highlights(buf: &mut [u8], amount: f32) {
    if amount == 0.0 {
        return;
    }
    map_linear_rgb(buf, |rgb| highlights_rgb(rgb, amount));
}

/// Per-pixel highlights on linear RGB; the body of [`highlights`].
pub(crate) fn highlights_rgb(rgb: [f32; 3], amount: f32) -> [f32; 3] {
    let y = luminance(rgb);
    let mask = smoothstep(0.45, 1.0, y);
    let target = if amount > 0.0 {
        y + amount * mask * (1.0 - y)
    } else {
        y * (1.0 + amount * mask)
    };
    scale_luminance(rgb, y, target)
}

/// Adjust the dark end. `amount` is expected in `[-1, 1]`; positive values
/// open shadows and negative values deepen them. Zero is an exact no-op.
/// Linear-light, with Rec.709 luminance; pixel-local.
pub fn shadows(buf: &mut [u8], amount: f32) {
    if amount == 0.0 {
        return;
    }
    map_linear_rgb(buf, |rgb| shadows_rgb(rgb, amount));
}

/// Per-pixel shadows on linear RGB; the body of [`shadows`].
pub(crate) fn shadows_rgb(rgb: [f32; 3], amount: f32) -> [f32; 3] {
    let y = luminance(rgb);
    let mask = 1.0 - smoothstep(0.0, 0.55, y);
    let target = if amount > 0.0 {
        y + amount * mask * (0.55 - y).max(0.0)
    } else {
        y * (1.0 + amount * mask)
    };
    scale_luminance(rgb, y, target)
}

/// Shift colour temperature using Bradford chromatic adaptation in CIE XYZ.
/// `amount` is expected in `[-1, 1]`; `-1` maps D65 toward 10,000 K, `0` is
/// D65 (6504 K), and `1` maps toward 4000 K. Zero is an exact no-op.
/// Linear-light sRGB through CIE XYZ and Bradford LMS; pixel-local.
pub fn color_temperature(buf: &mut [u8], amount: f32) {
    if amount == 0.0 {
        return;
    }
    let gains = color_temperature_gains(amount);
    map_linear_rgb(buf, |rgb| apply_bradford_gains(rgb, gains));
}

/// Bradford LMS gains for [`color_temperature`], computed once per call. Apply
/// them per pixel with `apply_bradford_gains`.
pub(crate) fn color_temperature_gains(amount: f32) -> [f32; 3] {
    let kelvin = if amount > 0.0 {
        6504.0 - amount * 2504.0
    } else {
        6504.0 + (-amount) * 3496.0
    };
    adaptation_gains(D65_XYZ, cct_white_xyz(kelvin as f64))
}

/// Compute Bradford LMS gains that make an sRGB sample neutral at the same
/// CIE Y luminance. This is pure and does not require an image, so a picker UI
/// can call it immediately after sampling one pixel. Gains are clamped to
/// `[0.25, 4.0]`; a black or already-neutral sample returns the identity.
/// The sample is decoded to linear-light sRGB, then CIE XYZ and Bradford LMS.
pub fn neutral_balance_from_sample(sample: [u8; 3]) -> NeutralBalance {
    neutral_balance_from_linear([
        srgb_to_linear(sample[0]),
        srgb_to_linear(sample[1]),
        srgb_to_linear(sample[2]),
    ])
}

/// The same computation as [`neutral_balance_from_sample`] for a colour that is
/// already linear-light sRGB (for example an averaged illuminant estimate).
/// Equal channels, or a luminance at or below `1e-6`, return the identity.
/// Gains are clamped to `[0.25, 4.0]`. Works through CIE XYZ and Bradford LMS.
pub fn neutral_balance_from_linear(rgb: [f32; 3]) -> NeutralBalance {
    if rgb[0] == rgb[1] && rgb[1] == rgb[2] {
        return NeutralBalance::IDENTITY;
    }
    let xyz = mul3(RGB_TO_XYZ, rgb);
    if xyz[1] <= 1.0e-6 {
        return NeutralBalance::IDENTITY;
    }
    let source_lms = mul3(BRADFORD, xyz);
    let target_lms = mul3(BRADFORD, [D65_XYZ[0] * xyz[1], xyz[1], D65_XYZ[2] * xyz[1]]);
    let gain = |target: f32, source: f32| {
        if source.abs() <= 1.0e-6 {
            1.0
        } else {
            (target / source).clamp(0.25, 4.0)
        }
    };
    NeutralBalance {
        l: gain(target_lms[0], source_lms[0]),
        m: gain(target_lms[1], source_lms[1]),
        s: gain(target_lms[2], source_lms[2]),
    }
}

/// Apply a Bradford LMS neutral-colour correction. Identity gains are an exact
/// no-op. Linear-light sRGB through CIE XYZ and Bradford LMS; pixel-local.
pub fn neutral_balance(buf: &mut [u8], balance: NeutralBalance) {
    if balance.is_identity() {
        return;
    }
    let gains = neutral_balance_gains(balance);
    map_linear_rgb(buf, |rgb| apply_bradford_gains(rgb, gains));
}

/// Bradford LMS gains of a [`NeutralBalance`]. Apply them per pixel with
/// `apply_bradford_gains`.
pub(crate) fn neutral_balance_gains(balance: NeutralBalance) -> [f32; 3] {
    [balance.l, balance.m, balance.s]
}

/// Per-pixel neutral balance on linear RGB; the body of [`neutral_balance`].
#[allow(dead_code)]
pub(crate) fn neutral_balance_rgb(rgb: [f32; 3], balance: NeutralBalance) -> [f32; 3] {
    apply_bradford_gains(rgb, neutral_balance_gains(balance))
}

/// Apply a radius-1 Gaussian unsharp mask. `amount` is expected in `[0, 2]`;
/// zero is an exact no-op. The 3x3 separable `[1, 2, 1] / 4` blur keeps the
/// kernel small enough for interactive CPU previews while catching one-pixel
/// edge softness typical of a display-sized photo. Works per channel in
/// linear-light sRGB (no luminance weighting). Not pixel-local: it takes the
/// whole `width` and `height` and reads neighbouring rows, so it needs the whole
/// image (a row band would treat its own edge rows as the image border).
pub fn sharpen(buf: &mut [u8], width: u32, height: u32, amount: f32) {
    if amount == 0.0 || !valid_rgba(buf, width, height) {
        return;
    }
    let w = width as usize;
    let h = height as usize;
    let count = w * h;
    let mut linear = vec![[0.0f32; 3]; count];
    for (i, px) in buf.as_chunks::<4>().0.iter().enumerate() {
        linear[i] = [
            srgb_to_linear(px[0]),
            srgb_to_linear(px[1]),
            srgb_to_linear(px[2]),
        ];
    }
    let mut horizontal = vec![[0.0f32; 3]; count];
    for y in 0..h {
        for x in 0..w {
            let left = linear[y * w + x.saturating_sub(1)];
            let mid = linear[y * w + x];
            let right = linear[y * w + (x + 1).min(w - 1)];
            for c in 0..3 {
                horizontal[y * w + x][c] = (left[c] + 2.0 * mid[c] + right[c]) * 0.25;
            }
        }
    }
    for (i, px) in buf.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let y = i / w;
        let x = i % w;
        let top = horizontal[y.saturating_sub(1) * w + x];
        let mid = horizontal[y * w + x];
        let bottom = horizontal[(y + 1).min(h - 1) * w + x];
        for c in 0..3 {
            let blurred = (top[c] + 2.0 * mid[c] + bottom[c]) * 0.25;
            px[c] = linear_to_srgb(linear[i][c] + amount * (linear[i][c] - blurred));
        }
    }
}

/// Warm monochrome duotone. `amount` is expected in `[0, 1]`; zero is an
/// exact no-op and one maps linear luminance between fixed brown-black and
/// cream-white endpoints. Linear-light, with Rec.709 luminance; pixel-local.
pub fn sepia(buf: &mut [u8], amount: f32) {
    if amount == 0.0 {
        return;
    }
    map_linear_rgb(buf, |rgb| sepia_rgb(rgb, amount));
}

const SEPIA_SHADOW: [f32; 3] = [0.035, 0.012, 0.004];
const SEPIA_HIGHLIGHT: [f32; 3] = [1.0, 0.78, 0.48];

/// Per-pixel sepia on linear RGB; the body of [`sepia`].
pub(crate) fn sepia_rgb(rgb: [f32; 3], amount: f32) -> [f32; 3] {
    let y = luminance(rgb);
    let duo = lerp3(SEPIA_SHADOW, SEPIA_HIGHLIGHT, y);
    lerp3(rgb, duo, amount)
}

/// User-colour duotone. The selected sRGB colour supplies the shadow endpoint
/// at 8 percent intensity and white supplies the highlight endpoint. `amount`
/// is expected in `[0, 1]`; zero is an exact no-op. Linear-light, with Rec.709
/// luminance; pixel-local.
pub fn tint(buf: &mut [u8], color: [u8; 3], amount: f32) {
    if amount == 0.0 {
        return;
    }
    let shadow = tint_shadow(color);
    map_linear_rgb(buf, |rgb| tint_rgb(rgb, shadow, amount));
}

/// Linear shadow endpoint of [`tint`] for a picked sRGB colour, computed once
/// per call.
pub(crate) fn tint_shadow(color: [u8; 3]) -> [f32; 3] {
    let picked = [
        srgb_to_linear(color[0]),
        srgb_to_linear(color[1]),
        srgb_to_linear(color[2]),
    ];
    [picked[0] * 0.08, picked[1] * 0.08, picked[2] * 0.08]
}

/// Per-pixel tint on linear RGB given the `tint_shadow` endpoint; the body of
/// [`tint`].
pub(crate) fn tint_rgb(rgb: [f32; 3], shadow: [f32; 3], amount: f32) -> [f32; 3] {
    let duo = lerp3(shadow, [1.0; 3], luminance(rgb));
    lerp3(rgb, duo, amount)
}

/// Black and white through a coloured optical filter, in linear-light Rec.709.
/// Each channel weight is its Rec.709 luminance weight times `0.15 + 0.85 * f`,
/// where `f` is the filter's linear channel value, renormalised to sum to one. The
/// 0.15 floor keeps a saturated primary filter from zeroing the other channels,
/// and a neutral filter colour reduces to plain Rec.709 luminance, so neutral
/// grey maps to itself. `amount` is expected in `[0, 1]` and blends from the
/// original colour to the filtered grey; zero is an exact no-op. Pixel-local.
pub fn filtered_bw(buf: &mut [u8], color: [u8; 3], amount: f32) {
    if amount == 0.0 {
        return;
    }
    let weights = filtered_bw_weights(color);
    map_linear_rgb(buf, |rgb| filtered_bw_rgb(rgb, weights, amount));
}

/// Normalised channel weights of [`filtered_bw`] for a filter colour, computed
/// once per call.
pub(crate) fn filtered_bw_weights(color: [u8; 3]) -> [f32; 3] {
    const W709: [f32; 3] = [0.2126, 0.7152, 0.0722];
    let mut weights = [0.0f32; 3];
    for c in 0..3 {
        weights[c] = W709[c] * (0.15 + 0.85 * srgb_to_linear(color[c]));
    }
    let total = weights[0] + weights[1] + weights[2];
    for weight in &mut weights {
        *weight /= total;
    }
    weights
}

/// Per-pixel filtered black and white on linear RGB given the
/// `filtered_bw_weights`; the body of [`filtered_bw`].
pub(crate) fn filtered_bw_rgb(rgb: [f32; 3], weights: [f32; 3], amount: f32) -> [f32; 3] {
    let y = weights[0] * rgb[0] + weights[1] * rgb[1] + weights[2] * rgb[2];
    // Full strength returns the grey itself: a lerp at one can miss `y`
    // by an ulp per channel and round the three channels apart.
    if amount == 1.0 {
        [y; 3]
    } else {
        lerp3(rgb, [y; 3], amount)
    }
}

/// Keep colour inside a radial region and go linear-light Rec.709 monochrome
/// outside it. A pixel's centre `(x + 0.5, top + row + 0.5)` is measured from
/// `centre` (fractions of the whole image's width and height) and divided by
/// half the longer side, giving `d`. The mono weight is
/// `m = amount * smoothstep(size, size + delta, d)` with
/// `delta = max(0.60 * (1 - sharpness), 0.02)`, so `size` is the colour
/// radius and `sharpness` narrows the feather. Pixels with `m == 0` are
/// skipped untouched. `amount`, `size`, `sharpness` and `centre` are expected
/// in `[0, 1]`; zero `amount` is an exact no-op. Position comes from `band`
/// alone, so any split of an image into row bands gives identical bytes.
pub fn focal_bw(
    buf: &mut [u8],
    width: u32,
    band: Band,
    amount: f32,
    size: f32,
    sharpness: f32,
    centre: [f32; 2],
) {
    if amount == 0.0 || width == 0 || band.full_height == 0 {
        return;
    }
    let row_len = width as usize * 4;
    if !buf.len().is_multiple_of(row_len) || buf.is_empty() {
        return;
    }
    let rows = buf.len() / row_len;
    if band.top as usize + rows > band.full_height as usize {
        return;
    }
    let w = width as f32;
    let h = band.full_height as f32;
    let (cx, cy) = (centre[0] * w, centre[1] * h);
    let half_span = 0.5 * w.max(h);
    let delta = (0.60 * (1.0 - sharpness)).max(0.02);
    for (r, row) in buf.chunks_exact_mut(row_len).enumerate() {
        let py = (band.top as usize + r) as f32 + 0.5;
        for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let d = (x as f32 + 0.5 - cx).hypot(py - cy) / half_span;
            let m = amount * smoothstep(size, size + delta, d);
            if m == 0.0 {
                continue;
            }
            let rgb = [
                srgb_to_linear(px[0]),
                srgb_to_linear(px[1]),
                srgb_to_linear(px[2]),
            ];
            let y = luminance(rgb);
            // Full strength returns the grey itself, as in `filtered_bw`: a
            // lerp at one can miss `y` by an ulp and split the channels.
            let out = if m == 1.0 {
                [y; 3]
            } else {
                lerp3(rgb, [y; 3], m)
            };
            px[0] = linear_to_srgb(out[0]);
            px[1] = linear_to_srgb(out[1]);
            px[2] = linear_to_srgb(out[2]);
        }
    }
}

/// One separable box-blur pass over a linear RGB plane: a horizontal pass into
/// `scratch`, then a vertical pass back into `plane`, so each output is the
/// mean of the `(2 * radius + 1)` squared window around it. Edges clamp to the
/// border pixel. A running sum (accumulated in `f64`) slides the window, so the
/// cost is O(1) per pixel however large `radius` is. It needs a full-frame
/// `scratch` (`width * height` pixels): callers hold the whole image as one
/// linear plane plus one same-size scratch, which is why Soft Focus and Glow
/// run in the whole-buffer stage and never on row bands. Callers apply it three
/// times to approximate a Gaussian. `radius == 0` is a no-op, as are a `plane`
/// or `scratch` too small for `width * height`. Single-threaded with a fixed
/// traversal order, so the result is deterministic.
pub fn box_blur(
    plane: &mut [[f32; 3]],
    width: usize,
    height: usize,
    radius: usize,
    scratch: &mut [[f32; 3]],
) {
    let len = width * height;
    if radius == 0 || len == 0 || plane.len() != len || scratch.len() < len {
        return;
    }
    let window = (2 * radius + 1) as f64;
    // Horizontal: plane -> scratch; vertical: scratch -> plane.
    let horizontal = Axis {
        lines: height,
        line_len: width,
        line_stride: width,
        step: 1,
    };
    let vertical = Axis {
        lines: width,
        line_len: height,
        line_stride: 1,
        step: width,
    };
    blur_axis(plane, &mut scratch[..len], horizontal, radius, window);
    blur_axis(&scratch[..len], plane, vertical, radius, window);
}

/// Geometry of one blur pass: `lines` lines of `line_len` pixels, line `n`
/// starting at `n * line_stride` with its pixels `step` apart.
#[derive(Clone, Copy)]
struct Axis {
    lines: usize,
    line_len: usize,
    line_stride: usize,
    step: usize,
}

/// Blur every line of `src` into `dst` along one axis.
fn blur_axis(src: &[[f32; 3]], dst: &mut [[f32; 3]], axis: Axis, radius: usize, window: f64) {
    let Axis {
        lines,
        line_len,
        line_stride,
        step,
    } = axis;
    let last = line_len as isize - 1;
    let r = radius as isize;
    for line in 0..lines {
        let start = line * line_stride;
        let at = |i: isize| src[start + i.clamp(0, last) as usize * step];
        let mut sum = [0.0f64; 3];
        for i in -r..=r {
            let p = at(i);
            for c in 0..3 {
                sum[c] += p[c] as f64;
            }
        }
        for i in 0..line_len as isize {
            let out = &mut dst[start + i as usize * step];
            for c in 0..3 {
                out[c] = (sum[c] / window) as f32;
            }
            let (add, sub) = (at(i + r + 1), at(i - r));
            for c in 0..3 {
                sum[c] += add[c] as f64 - sub[c] as f64;
            }
        }
    }
}

/// Soft focus: blend a blurred copy of the photo back over it, in linear
/// light, outside a radial region. The copy is blurred three box passes at
/// `r = max(1, round(0.02 * max(W, H)))`, a fixed fraction of the long side so
/// a preview proxy and the export agree; `amount` drives only the blend. The
/// mask is `focal_bw`'s: the pixel centre `(x + 0.5, y + 0.5)` measured from
/// `centre` (fractions of the image) over half the longer side gives `d`, and
/// `m = amount * smoothstep(size, size + delta, d)` with
/// `delta = max(0.60 * (1 - sharpness), 0.02)`. Pixels with `m == 0` keep
/// their bytes; alpha is never changed. Zero `amount`, a zero dimension or a
/// buffer that is not `width * height * 4` bytes is an exact no-op. Needs the
/// whole image at once (see [`box_blur`]).
pub fn soft_focus(
    buf: &mut [u8],
    width: u32,
    height: u32,
    amount: f32,
    size: f32,
    sharpness: f32,
    centre: [f32; 2],
) {
    if amount == 0.0 || width == 0 || height == 0 {
        return;
    }
    let (w, h) = (width as usize, height as usize);
    if buf.len() != w * h * 4 {
        return;
    }
    let sharp = decode_plane(buf);
    let mut blurred = sharp.clone();
    let mut scratch = vec![[0.0f32; 3]; w * h];
    let radius = ((0.02 * w.max(h) as f64).round() as usize).max(1);
    for _ in 0..3 {
        box_blur(&mut blurred, w, h, radius, &mut scratch);
    }
    let (cx, cy) = (centre[0] * width as f32, centre[1] * height as f32);
    let half_span = 0.5 * (width.max(height) as f32);
    let delta = (0.60 * (1.0 - sharpness)).max(0.02);
    for (i, px) in buf.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = ((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
        let d = (x - cx).hypot(y - cy) / half_span;
        let m = amount * smoothstep(size, size + delta, d);
        if m == 0.0 {
            continue;
        }
        let out = lerp3(sharp[i], blurred[i], m);
        px[0] = linear_to_srgb(out[0]);
        px[1] = linear_to_srgb(out[1]);
        px[2] = linear_to_srgb(out[2]);
    }
}

/// Glow: bloom the bright parts of the photo, in linear light. The source is
/// bright-biased, `h = p * Y(p)` per channel with `Y` the Rec.709 luminance;
/// it is blurred with three box passes at
/// `r = max(1, round((1 + 24 * radius) * max(W, H) / 1024))` pixels, so the
/// spread scales with the image, and screened over the photo:
/// `out = 1 - (1 - p) * (1 - intensity * blurred_h)`. Alpha is never changed.
/// Zero `intensity`, a zero dimension or a buffer that is not
/// `width * height * 4` bytes is an exact no-op. Needs the whole image at once
/// (see [`box_blur`]).
pub fn glow(buf: &mut [u8], width: u32, height: u32, intensity: f32, radius: f32) {
    if intensity == 0.0 || width == 0 || height == 0 {
        return;
    }
    let (w, h) = (width as usize, height as usize);
    if buf.len() != w * h * 4 {
        return;
    }
    let base = decode_plane(buf);
    let mut bright: Vec<[f32; 3]> = base
        .iter()
        .map(|&p| {
            let y = luminance(p);
            [p[0] * y, p[1] * y, p[2] * y]
        })
        .collect();
    let mut scratch = vec![[0.0f32; 3]; w * h];
    let pixels = (1.0 + 24.0 * radius as f64) * w.max(h) as f64 / 1024.0;
    let r = (pixels.round() as usize).max(1);
    for _ in 0..3 {
        box_blur(&mut bright, w, h, r, &mut scratch);
    }
    for ((px, p), b) in buf
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(&base)
        .zip(&bright)
    {
        for c in 0..3 {
            px[c] = linear_to_srgb(1.0 - (1.0 - p[c]) * (1.0 - intensity * b[c]));
        }
    }
}

fn decode_plane(buf: &[u8]) -> Vec<[f32; 3]> {
    buf.as_chunks::<4>()
        .0
        .iter()
        .map(|px| {
            [
                srgb_to_linear(px[0]),
                srgb_to_linear(px[1]),
                srgb_to_linear(px[2]),
            ]
        })
        .collect()
}

/// Graduated tint: a coloured, darkened band fading out down the frame, in
/// linear light (Rec.709 luminance) with the gradient axis vertical (theta = 0). With
/// `T = srgb_to_linear(color)`, each row at `v = (top + r + 0.5) / full_height`
/// has `t = split - v`, `delta = max(0.5 * feather, 0.01)`,
/// `g = smoothstep(-delta, delta, t)` and `w = amount * g`. A pixel with linear
/// colour `I` and luminance `Y` becomes `lerp(I, D, w)` where
/// `D_c = lerp(I_c * T_c, Y * T_c, 0.5) * (1 - 0.5 * shade)`. Rows with
/// `w == 0` are skipped untouched; alpha is never changed. `amount`, `shade`,
/// `feather` and `split` are expected in `[0, 1]`; zero `amount` is an exact
/// no-op. Position comes from `band` alone, never from the buffer's own row
/// count, so any split into row bands gives identical bytes.
#[allow(clippy::too_many_arguments)]
pub fn graduated_tint(
    buf: &mut [u8],
    width: u32,
    band: Band,
    color: [u8; 3],
    amount: f32,
    shade: f32,
    feather: f32,
    split: f32,
) {
    if amount == 0.0 || width == 0 || band.full_height == 0 {
        return;
    }
    let row_len = width as usize * 4;
    if !buf.len().is_multiple_of(row_len) || buf.is_empty() {
        return;
    }
    let rows = buf.len() / row_len;
    if band.top as usize + rows > band.full_height as usize {
        return;
    }
    let target = [
        srgb_to_linear(color[0]),
        srgb_to_linear(color[1]),
        srgb_to_linear(color[2]),
    ];
    let full = band.full_height as f32;
    let delta = (0.5 * feather).max(0.01);
    let keep = 1.0 - 0.5 * shade;
    for (r, row) in buf.chunks_exact_mut(row_len).enumerate() {
        let v = ((band.top as usize + r) as f32 + 0.5) / full;
        let w = amount * smoothstep(-delta, delta, split - v);
        if w == 0.0 {
            continue;
        }
        for px in row.as_chunks_mut::<4>().0.iter_mut() {
            let rgb = [
                srgb_to_linear(px[0]),
                srgb_to_linear(px[1]),
                srgb_to_linear(px[2]),
            ];
            let y = luminance(rgb);
            let mut dark = [0.0f32; 3];
            for c in 0..3 {
                let a = rgb[c] * target[c];
                let b = y * target[c];
                dark[c] = (a + (b - a) * 0.5) * keep;
            }
            let out = lerp3(rgb, dark, w);
            px[0] = linear_to_srgb(out[0]);
            px[1] = linear_to_srgb(out[1]);
            px[2] = linear_to_srgb(out[2]);
        }
    }
}

/// Smallest allowed `white - black` (linear light) for a levels stretch.
pub const MIN_LEVELS_SPAN: f32 = 0.05;
/// Fraction of opaque pixels clipped at each end when auto levels picks its
/// black and white points (0.5 percent), so one hot or dead pixel cannot set
/// either point.
pub const AUTO_LEVELS_CLIP: f64 = 0.005;
/// Auto levels reports "already uses its range" when the black point is at or
/// below this sRGB code value...
pub const AUTO_LEVELS_FULL_BLACK: u8 = 2;
/// ...and the white point is at or above this sRGB code value.
pub const AUTO_LEVELS_FULL_WHITE: u8 = 253;

/// Linear-light levels: every channel becomes `(c - black) / (white - black)`
/// clamped to `[0, 1]`, with the same black and white for all three channels so
/// no colour cast is introduced. Alpha is untouched. `(0, 1)` is an exact
/// no-op. Pixel-local, so it needs no band.
pub fn levels(buf: &mut [u8], black: f32, white: f32) {
    if (black == 0.0 && white == 1.0) || black >= white || black.is_nan() || white.is_nan() {
        return;
    }
    let span = white - black;
    map_linear_rgb(buf, |rgb| levels_rgb(rgb, black, span));
}

/// Per-pixel levels on linear RGB, with `span = white - black`; the body of
/// [`levels`].
pub(crate) fn levels_rgb(rgb: [f32; 3], black: f32, span: f32) -> [f32; 3] {
    [
        ((rgb[0] - black) / span).clamp(0.0, 1.0),
        ((rgb[1] - black) / span).clamp(0.0, 1.0),
        ((rgb[2] - black) / span).clamp(0.0, 1.0),
    ]
}

/// Pixel budget of [`analysis_sample`]: about one megapixel.
pub const ANALYSIS_SAMPLE_PIXELS: u64 = 1_000_000;

/// A small RGBA8 sample of a photo for whole-buffer statistics
/// ([`auto_levels`], [`auto_color`]), so analysis never walks a full-resolution
/// decode on the UI thread. Returns `(width, height, pixels)`.
///
/// With `k = max(1, ceil(sqrt(w * h / 1_000_000)))`, a photo of one megapixel
/// or less (`k == 1`) is returned borrowed and bit-identical. Otherwise the
/// sample is `ceil(w / k) x ceil(h / k)` and each `k x k` block contributes ONE
/// source pixel, at an offset inside the block taken from an integer hash of
/// the block coordinates (clamped to the image edge for partial blocks). The
/// jitter stops a texture whose period divides `k` from aliasing onto a single
/// phase.
///
/// Why not average: averaging shrinks the percentile tails that Auto Contrast
/// reads and blends alpha-0 and clipped pixels into their neighbours, which
/// defeats the per-pixel exclusion gates. One pixel per block keeps per-pixel
/// semantics and is an unbiased sample. A buffer whose length does not match
/// the dimensions is returned borrowed.
pub fn analysis_sample(w: u32, h: u32, rgba: &[u8]) -> (u32, u32, std::borrow::Cow<'_, [u8]>) {
    use std::borrow::Cow;
    let (wl, hl) = (w as u64, h as u64);
    if wl * hl * 4 != rgba.len() as u64 || wl * hl <= ANALYSIS_SAMPLE_PIXELS {
        return (w, h, Cow::Borrowed(rgba));
    }
    let k = ((wl * hl) as f64 / ANALYSIS_SAMPLE_PIXELS as f64)
        .sqrt()
        .ceil()
        .max(1.0) as u64;
    let (ow, oh) = (wl.div_ceil(k), hl.div_ceil(k));
    let mut out = Vec::with_capacity((ow * oh * 4) as usize);
    for by in 0..oh {
        for bx in 0..ow {
            let mut z = (bx << 32 | by).wrapping_add(0x9E37_79B9_7F4A_7C15);
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^= z >> 31;
            let x = (bx * k + (z & 0xFFFF_FFFF) % k).min(wl - 1);
            let y = (by * k + (z >> 32) % k).min(hl - 1);
            let i = ((y * wl + x) * 4) as usize;
            out.extend_from_slice(&rgba[i..i + 4]);
        }
    }
    (ow as u32, oh as u32, Cow::Owned(out))
}

/// Estimate linear-light `(black, white)` points for [`levels`] from RGBA8
/// pixels, using Rec.709 luminance. Whole-buffer statistic. Pixels with alpha 0 (the transparent corners straighten exposes) are
/// skipped. Each remaining pixel's linear luminance is encoded to a byte and
/// counted in a 256-bin integer histogram; black and white are the encoded
/// values at the 0.5th and 99.5th percentile ([`AUTO_LEVELS_CLIP`]), converted
/// back to linear. Returns `None`, the honest no-op, when there are no opaque
/// pixels, when the span is under [`MIN_LEVELS_SPAN`], or when the photo already
/// spans the range (black at or below code [`AUTO_LEVELS_FULL_BLACK`] and white
/// at or above [`AUTO_LEVELS_FULL_WHITE`]).
pub fn auto_levels(rgba: &[u8]) -> Option<(f32, f32)> {
    let mut hist = [0u64; 256];
    let mut n = 0u64;
    for px in rgba.as_chunks::<4>().0 {
        if px[3] == 0 {
            continue;
        }
        let y = luminance([
            srgb_to_linear(px[0]),
            srgb_to_linear(px[1]),
            srgb_to_linear(px[2]),
        ]);
        hist[linear_to_srgb(y) as usize] += 1;
        n += 1;
    }
    if n == 0 {
        return None;
    }
    // Skip exactly floor(n * clip) pixels at each end, then read the next one.
    let skip = (n as f64 * AUTO_LEVELS_CLIP).floor() as u64;
    let find = |target: u64| {
        let mut cum = 0u64;
        for (v, count) in hist.iter().enumerate() {
            cum += count;
            if cum >= target {
                return v as u8;
            }
        }
        255
    };
    let black_code = find(skip + 1);
    let white_code = find(n - skip);
    if black_code <= AUTO_LEVELS_FULL_BLACK && white_code >= AUTO_LEVELS_FULL_WHITE {
        return None;
    }
    let (black, white) = (srgb_to_linear(black_code), srgb_to_linear(white_code));
    if white - black < MIN_LEVELS_SPAN {
        return None;
    }
    Some((black, white))
}

/// Auto colour pixels with linear luminance below this are excluded from the
/// grey-world mean: near-black pixels carry mostly noise and bias the colour.
pub const AUTO_COLOR_MIN_LUMINANCE: f32 = 0.01;
/// Auto colour excludes a pixel when any channel byte is at or above this:
/// clipped highlights have lost their true colour.
pub const AUTO_COLOR_CLIP_BYTE: u8 = 250;
/// Auto colour clamps each Bradford gain to `[1/AUTO_COLOR_MAX_GAIN, AUTO_COLOR_MAX_GAIN]`
/// (0.5..2.0), tighter than the stored op's validator range of 0.25..4.0.
pub const AUTO_COLOR_MAX_GAIN: f32 = 2.0;
/// Auto colour returns `None` when every gain is within this of 1.0, so it
/// never stores an invisible nudge.
pub const AUTO_COLOR_DEAD_BAND: f32 = 0.02;

/// Grey-world automatic colour: average the linear-light colour of the usable
/// pixels, treat that mean as the illuminant (a white point), and return the
/// Bradford gains that make it neutral, as a stored [`NeutralBalance`].
/// Linear-light sRGB through CIE XYZ and Bradford LMS; the usable-pixel test uses
/// Rec.709 luminance. Whole-buffer statistic.
///
/// Why grey-world: the only capture evidence (the reverse-engineering
/// dossier in the vault, filters/neutral-colour-picker.md:22) says the legacy app's one-click Auto Colour is
/// a white-point adjustment applied through the same Bradford engine as the
/// neutral picker. Grey-world estimates an illuminant, which is what the
/// Bradford adaptation needs, while white-patch keys off the brightest pixels
/// and is thrown by one hot pixel. Neither estimator was measured.
///
/// Pixels with alpha 0, linear luminance below [`AUTO_COLOR_MIN_LUMINANCE`], or
/// any channel byte at or above [`AUTO_COLOR_CLIP_BYTE`] are ignored. The sum is
/// accumulated in `f64` in fixed sequential order, so the result is
/// deterministic. `None` when no pixel is usable or every clamped gain is within
/// [`AUTO_COLOR_DEAD_BAND`] of 1.0.
pub fn auto_color(rgba: &[u8]) -> Option<NeutralBalance> {
    let mut sum = [0.0f64; 3];
    let mut n = 0u64;
    for px in rgba.as_chunks::<4>().0 {
        if px[3] == 0
            || px[0] >= AUTO_COLOR_CLIP_BYTE
            || px[1] >= AUTO_COLOR_CLIP_BYTE
            || px[2] >= AUTO_COLOR_CLIP_BYTE
        {
            continue;
        }
        let rgb = [
            srgb_to_linear(px[0]),
            srgb_to_linear(px[1]),
            srgb_to_linear(px[2]),
        ];
        if luminance(rgb) < AUTO_COLOR_MIN_LUMINANCE {
            continue;
        }
        for c in 0..3 {
            sum[c] += rgb[c] as f64;
        }
        n += 1;
    }
    if n == 0 {
        return None;
    }
    let mean = [
        (sum[0] / n as f64) as f32,
        (sum[1] / n as f64) as f32,
        (sum[2] / n as f64) as f32,
    ];
    let raw = neutral_balance_from_linear(mean);
    let clamp = |g: f32| g.clamp(1.0 / AUTO_COLOR_MAX_GAIN, AUTO_COLOR_MAX_GAIN);
    let balance = NeutralBalance {
        l: clamp(raw.l),
        m: clamp(raw.m),
        s: clamp(raw.s),
    };
    if [balance.l, balance.m, balance.s]
        .iter()
        .all(|g| (g - 1.0).abs() <= AUTO_COLOR_DEAD_BAND)
    {
        return None;
    }
    Some(balance)
}

/// Maximum number of red-eye regions in one operation.
pub const RED_EYE_MAX_REGIONS: usize = 8;
/// Red-eye redness weight ramps from 0 at this linear `r / max(g, b)` ratio...
///
/// Linear ratios: pupil `[200,30,30]` is about 44; warm skin `[220,170,140]` is
/// about 1.8; redder skin `[230,150,120]` is about 2.6. Starting at 4 leaves
/// margin over the skin cases.
pub const RED_EYE_RATIO_LO: f32 = 4.0;
/// ...to 1 at this ratio. A dim red pupil such as `[150,60,60]` (about 6.7)
/// still gets a partial weight; the saturated pupil gets a full one.
pub const RED_EYE_RATIO_HI: f32 = 12.0;
/// Pixels with linear luminance below this are left alone: the ratio of two
/// near-zero channels is noise.
pub const RED_EYE_MIN_LUMINANCE: f32 = 0.005;
/// The region mask is 1 inside this fraction of the ellipse radius and feathers
/// to 0 at the edge, so the fix does not read as a pasted disc.
pub const RED_EYE_FEATHER_START: f32 = 0.75;

/// Manual red-eye reduction over normalised rectangles `x, y, w, h` of the
/// whole image. Each region is the ellipse inscribed in its rectangle with a
/// smoothstep feather over the outer 25 percent of the radius; overlapping
/// regions take the maximum mask. Inside, per pixel in linear light, the
/// redness weight is `smoothstep(RED_EYE_RATIO_LO, RED_EYE_RATIO_HI, r /
/// max(g, b))`, and red becomes `lerp(r, (g + b) / 2, strength * mask *
/// redness)`. Green, blue and alpha are untouched, as are pixels under the
/// Rec.709 luminance floor and pixels with zero weight. Position comes from `band`
/// alone, so any split of an image into row bands gives identical bytes.
/// `strength == 0` or no regions is an exact no-op.
pub fn red_eye(buf: &mut [u8], width: u32, band: Band, strength: f32, regions: &[[f32; 4]]) {
    if strength == 0.0 || regions.is_empty() || width == 0 || band.full_height == 0 {
        return;
    }
    let row_len = width as usize * 4;
    if !buf.len().is_multiple_of(row_len) || buf.is_empty() {
        return;
    }
    let rows = buf.len() / row_len;
    if band.top as usize + rows > band.full_height as usize {
        return;
    }
    let w = width as f32;
    let h = band.full_height as f32;
    // (cx, cy, rx, ry) in pixels.
    let ellipses: Vec<[f32; 4]> = regions
        .iter()
        .map(|r| {
            [
                (r[0] + r[2] * 0.5) * w,
                (r[1] + r[3] * 0.5) * h,
                (r[2] * w * 0.5).max(1.0e-3),
                (r[3] * h * 0.5).max(1.0e-3),
            ]
        })
        .collect();
    for (r, row) in buf.chunks_exact_mut(row_len).enumerate() {
        let py = (band.top as usize + r) as f32 + 0.5;
        for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let fx = x as f32 + 0.5;
            let mut mask = 0.0f32;
            for e in &ellipses {
                let d = ((fx - e[0]) / e[2]).hypot((py - e[1]) / e[3]);
                mask = mask.max(1.0 - smoothstep(RED_EYE_FEATHER_START, 1.0, d));
            }
            if mask == 0.0 {
                continue;
            }
            let rgb = [
                srgb_to_linear(px[0]),
                srgb_to_linear(px[1]),
                srgb_to_linear(px[2]),
            ];
            if luminance(rgb) < RED_EYE_MIN_LUMINANCE {
                continue;
            }
            let ratio = rgb[0] / rgb[1].max(rgb[2]).max(1.0e-6);
            let redness = smoothstep(RED_EYE_RATIO_LO, RED_EYE_RATIO_HI, ratio);
            let t = strength * mask * redness;
            if t == 0.0 {
                continue;
            }
            let target = (rgb[1] + rgb[2]) * 0.5;
            px[0] = linear_to_srgb(rgb[0] + (target - rgb[0]) * t);
        }
    }
}

/// Add deterministic monochrome film grain. `amount` is expected in `[0, 1]`;
/// zero is an exact no-op. A photo fingerprint and pixel index are mixed with
/// `seed` through SplitMix64, so repeated preview and export renders of the
/// same operation and pixels produce identical bytes without hidden state.
/// Noise is added in linear-light sRGB, weighted toward midtones by Rec.709
/// luminance. It takes the whole `width` and `height` and numbers pixels across
/// the whole buffer, so it runs on the whole image, not on row bands.
pub fn film_grain(buf: &mut [u8], width: u32, height: u32, amount: f32, seed: u64, source_id: u64) {
    if amount == 0.0 || !valid_rgba(buf, width, height) {
        return;
    }
    let photo_hash = source_id;
    for (i, px) in buf.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let random = splitmix64(seed ^ photo_hash ^ (i as u64).wrapping_mul(0x9e3779b97f4a7c15));
        let unit = ((random >> 40) as f32) / 16_777_215.0;
        let rgb = [
            srgb_to_linear(px[0]),
            srgb_to_linear(px[1]),
            srgb_to_linear(px[2]),
        ];
        let y = luminance(rgb);
        let midtone = 0.35 + 0.65 * (4.0 * y * (1.0 - y)).clamp(0.0, 1.0);
        let noise = (unit * 2.0 - 1.0) * amount * 0.12 * midtone;
        for c in 0..3 {
            px[c] = linear_to_srgb(rgb[c] + noise);
        }
    }
}

/// The grain must depend on the SOURCE PHOTO, not on the buffer it is applied to.
/// Two different inputs with the same source id get the same noise field, so an
/// earlier edit (exposure, crop, a different resolution) cannot reshuffle it.
#[test]
fn film_grain_follows_the_source_not_the_buffer() {
    let mut a = vec![128u8; 4 * 4 * 4];
    let mut b = vec![160u8; 4 * 4 * 4];
    for px in b.chunks_mut(4) {
        px[3] = 255;
    }
    for px in a.chunks_mut(4) {
        px[3] = 255;
    }
    let (a0, b0) = (a.clone(), b.clone());
    film_grain(&mut a, 4, 4, 0.6, 99, 0xdead_beef);
    film_grain(&mut b, 4, 4, 0.6, 99, 0xdead_beef);
    for i in 0..a.len() {
        if i % 4 == 3 {
            continue;
        }
        let na = i32::from(a[i]) - i32::from(a0[i]);
        let nb = i32::from(b[i]) - i32::from(b0[i]);
        // The noise field is source-seeded, so its sign is the same pixel for
        // pixel. The amplitude is not: the midtone weight scales it by the pixel's
        // own luminance, which is why a 128 grey and a 160 grey differ in size.
        // Near-zero deltas are skipped because rounding to 8 bits can flip a sign.
        if na.abs() >= 2 && nb.abs() >= 2 {
            assert_eq!(
                na.signum(),
                nb.signum(),
                "pixel {i}: the same source must give the same noise"
            );
        }
    }

    let mut c = a0.clone();
    film_grain(&mut c, 4, 4, 0.6, 99, 0x1234_5678);
    assert_ne!(a, c, "a different source must give different grain");
}

/// A rasterised text box ready to composite: fill and outline coverage masks
/// (one byte per pixel, `width * height`), the layer point that lands on the
/// destination `anchor`, a clockwise `rotation` in radians about that point,
/// and the two ARGB colours.
#[derive(Debug, Clone, Copy)]
pub struct TextLayer<'a> {
    /// Layer width in pixels.
    pub width: u32,
    /// Layer height in pixels.
    pub height: u32,
    /// Fill coverage, `0..=255`.
    pub fill: &'a [u8],
    /// Outline coverage, `0..=255`; empty for no outline.
    pub outline: &'a [u8],
    /// Layer coordinates, in pixels, of the rotation pivot.
    pub origin: [f32; 2],
    /// Destination coordinates, in pixels, the pivot lands on.
    pub anchor: [f32; 2],
    /// Clockwise rotation in radians.
    pub rotation: f32,
    /// Fill colour, ARGB.
    pub fill_argb: u32,
    /// Outline colour, ARGB.
    pub outline_argb: u32,
}

/// Grow a coverage mask by `radius` pixels with a Euclidean distance
/// transform, so the outline is round at every corner and costs the same at
/// any width. A pixel at distance `d` from the nearest half-covered pixel gets
/// coverage `radius + 0.5 - d`, clamped, and never less than its own fill.
pub fn outline_coverage(fill: &[u8], width: u32, height: u32, radius: f32) -> Vec<u8> {
    let (w, h) = (width as usize, height as usize);
    if radius <= 0.0 || w == 0 || h == 0 || fill.len() != w * h {
        return Vec::new();
    }
    const FAR: f64 = 1e30;
    let mut dist: Vec<f64> = fill
        .iter()
        .map(|&c| if c >= 128 { 0.0 } else { FAR })
        .collect();
    let mut line = vec![0.0f64; w.max(h)];
    let mut out = vec![0.0f64; w.max(h)];
    for y in 0..h {
        line[..w].copy_from_slice(&dist[y * w..(y + 1) * w]);
        squared_distance_1d(&line[..w], &mut out[..w]);
        dist[y * w..(y + 1) * w].copy_from_slice(&out[..w]);
    }
    for x in 0..w {
        for y in 0..h {
            line[y] = dist[y * w + x];
        }
        squared_distance_1d(&line[..h], &mut out[..h]);
        for y in 0..h {
            dist[y * w + x] = out[y];
        }
    }
    dist.iter()
        .zip(fill)
        .map(|(&d2, &f)| {
            let reach = f64::from(radius) + 0.5 - d2.sqrt();
            let edge = (reach.clamp(0.0, 1.0) * 255.0).round() as u8;
            edge.max(f)
        })
        .collect()
}

/// One pass of Felzenszwalb and Huttenlocher's squared distance transform:
/// `d[q]` becomes the least `(q - p)^2 + f[p]` over every `p`.
fn squared_distance_1d(f: &[f64], d: &mut [f64]) {
    let n = f.len();
    let mut v = vec![0usize; n];
    let mut z = vec![0.0f64; n + 1];
    let mut k = 0usize;
    z[0] = f64::NEG_INFINITY;
    z[1] = f64::INFINITY;
    let sq = |i: usize| (i * i) as f64;
    for q in 1..n {
        let mut s;
        loop {
            let p = v[k];
            s = ((f[q] + sq(q)) - (f[p] + sq(p))) / (2.0 * (q - p) as f64);
            // z[0] is minus infinity, so this never pops past the first slot.
            if s <= z[k] {
                k -= 1;
            } else {
                break;
            }
        }
        k += 1;
        v[k] = q;
        z[k] = s;
        z[k + 1] = f64::INFINITY;
    }
    k = 0;
    for (q, slot) in d.iter_mut().enumerate().take(n) {
        while z[k + 1] < q as f64 {
            k += 1;
        }
        let dq = q as f64 - v[k] as f64;
        *slot = dq * dq + f[v[k]];
    }
}

/// Composite a [`TextLayer`] over the whole RGBA8 buffer: the outline first,
/// then the fill over it, each blended with the straight-alpha "over"
/// operator on the encoded sRGB values. The layer is turned about its origin
/// and sampled bilinearly, so a rotated box has smooth edges. It reads its
/// position in the whole image, so it runs on the whole buffer, never on row
/// bands. Unlike the tone kernels it can raise alpha, so text drawn over the
/// transparent corners a straighten leaves stays visible.
pub fn composite_text(buf: &mut [u8], width: u32, height: u32, layer: &TextLayer) {
    let (lw, lh) = (layer.width as usize, layer.height as usize);
    if !valid_rgba(buf, width, height) || lw == 0 || lh == 0 || layer.fill.len() != lw * lh {
        return;
    }
    let has_outline = layer.outline.len() == lw * lh;
    let (sin, cos) = layer.rotation.sin_cos();
    // Destination bounding box of the turned layer.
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
            ((c >> 16) & 0xFF) as f32,
            ((c >> 8) & 0xFF) as f32,
            (c & 0xFF) as f32,
            ((c >> 24) & 0xFF) as f32 / 255.0,
        ]
    };
    let (fill, outline) = (argb(layer.fill_argb), argb(layer.outline_argb));
    let over = |px: &mut [u8], colour: [f32; 4], coverage: f32| {
        let a = colour[3] * coverage;
        if a <= 0.0 {
            return;
        }
        let da = f32::from(px[3]) / 255.0;
        let out_a = a + da * (1.0 - a);
        for c in 0..3 {
            let v = (colour[c] * a + f32::from(px[c]) * da * (1.0 - a)) / out_a;
            px[c] = v.round().clamp(0.0, 255.0) as u8;
        }
        px[3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
    };
    let w = width as usize;
    for y in ys {
        for x in xs.clone() {
            let (rx, ry) = (
                x as f32 + 0.5 - layer.anchor[0],
                y as f32 + 0.5 - layer.anchor[1],
            );
            let u = rx * cos + ry * sin + layer.origin[0] - 0.5;
            let v = -rx * sin + ry * cos + layer.origin[1] - 0.5;
            let i = (y * w + x) * 4;
            let px = &mut buf[i..i + 4];
            if has_outline {
                over(px, outline, sample(layer.outline, u, v));
            }
            over(px, fill, sample(layer.fill, u, v));
        }
    }
}

/// Smallest feather [`retouch_patch`] uses, a fraction of the radius. The
/// smoothstep edges `radius * (1 - feather)` and `radius` must never meet, or
/// the step divides by zero and the NaN survives the clamp as a black disc.
pub const RETOUCH_MIN_FEATHER: f32 = 0.02;

/// One clone-heal patch, in place: copy the disc of `radius` pixels around
/// `source` onto the disc around `target`, feathered into what is there.
///
/// Both centres are continuous pixel coordinates in this buffer (pixel `i`
/// covers `i..i + 1`), so the offset between them is fractional and the source
/// is read by bilinear interpolation. Before any target pixel is written the
/// source disc is frozen into a small copy, so a patch whose discs overlap
/// heals from the pixels as they stood, not from pixels it has just changed.
///
/// The weight at distance `d` from the target is
/// `opacity * (1 - smoothstep(radius * (1 - feather), radius, d))`, with the
/// feather floored at [`RETOUCH_MIN_FEATHER`]. Interpolation and blend run in
/// linear light. Each source tap is weighted by its own alpha and a tap outside
/// the buffer has no coverage at all, so a transparent straighten corner or an
/// off-frame source contributes nothing rather than black. The destination
/// keeps its own alpha. Target pixels outside the buffer are never written and
/// no index outside it is ever formed. A non-finite or non-positive radius, a
/// non-finite feather or an opacity of zero or less leaves the buffer as it
/// was, byte for byte, as does a target disc that touches no pixel.
#[allow(clippy::too_many_arguments)]
pub fn retouch_patch(
    buf: &mut [u8],
    width: u32,
    height: u32,
    target: [f64; 2],
    source: [f64; 2],
    radius: f64,
    feather: f32,
    opacity: f32,
) {
    if !valid_rgba(buf, width, height)
        || !radius.is_finite()
        || radius <= 0.0
        || !feather.is_finite()
        || !opacity.is_finite()
        || opacity <= 0.0
        || !target.iter().chain(&source).all(|v| v.is_finite())
    {
        return;
    }
    let opacity = opacity.min(1.0);
    let feather = feather.clamp(RETOUCH_MIN_FEATHER, 1.0) as f64;
    let inner = radius * (1.0 - feather);
    let (w, h) = (width as i64, height as i64);

    // Pixels whose centre lies inside the target disc, clipped to the buffer.
    let span = |c: f64, len: i64| {
        let lo = ((c - radius - 0.5).floor() as i64).max(0);
        let hi = ((c + radius - 0.5).ceil() as i64).min(len - 1);
        (lo, hi)
    };
    let (tx0, tx1) = span(target[0], w);
    let (ty0, ty1) = span(target[1], h);
    if tx0 > tx1 || ty0 > ty1 {
        return;
    }

    // Freeze every pixel a tap can reach: within radius + 1 of the source
    // centre, clipped to the buffer. A tap outside this box is outside the
    // buffer too, so it has no coverage.
    let reach = |c: f64, len: i64| {
        let lo = ((c - radius - 2.0).floor() as i64).max(0);
        let hi = ((c + radius + 2.0).ceil() as i64).min(len - 1);
        (lo, hi)
    };
    let (sx0, sx1) = reach(source[0], w);
    let (sy0, sy1) = reach(source[1], h);
    let frozen_w = (sx1 - sx0 + 1).max(0) as usize;
    let frozen_h = (sy1 - sy0 + 1).max(0) as usize;
    // Linear premultiplied colour and coverage per frozen pixel.
    let mut frozen = Vec::with_capacity(frozen_w * frozen_h);
    for y in sy0..sy0 + frozen_h as i64 {
        for x in sx0..sx0 + frozen_w as i64 {
            let i = ((y * w + x) * 4) as usize;
            let a = buf[i + 3] as f32 / 255.0;
            frozen.push([
                srgb_to_linear(buf[i]) * a,
                srgb_to_linear(buf[i + 1]) * a,
                srgb_to_linear(buf[i + 2]) * a,
                a,
            ]);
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
            // Bilinear read at the fractional source position.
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
                continue;
            }
            let src = [acc[0] / coverage, acc[1] / coverage, acc[2] / coverage];
            let mix = weight * coverage.min(1.0);
            let i = ((y * w + x) * 4) as usize;
            let dst = [
                srgb_to_linear(buf[i]),
                srgb_to_linear(buf[i + 1]),
                srgb_to_linear(buf[i + 2]),
            ];
            let out = lerp3(dst, src, mix);
            for c in 0..3 {
                buf[i + c] = linear_to_srgb(out[c]);
            }
        }
    }
}

fn valid_rgba(buf: &[u8], width: u32, height: u32) -> bool {
    width > 0
        && height > 0
        && (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4)
            == buf.len()
}

fn map_linear_rgb(buf: &mut [u8], mut map: impl FnMut([f32; 3]) -> [f32; 3]) {
    for px in buf.as_chunks_mut::<4>().0 {
        let rgb = [
            srgb_to_linear(px[0]),
            srgb_to_linear(px[1]),
            srgb_to_linear(px[2]),
        ];
        let out = map(rgb);
        for c in 0..3 {
            px[c] = linear_to_srgb(out[c]);
        }
    }
}

pub(crate) fn srgb_to_linear(v: u8) -> f32 {
    let x = v as f32 / 255.0;
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let x = if v <= 0.003_130_8 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    (x * 255.0).round().clamp(0.0, 255.0) as u8
}

pub(crate) fn luminance(rgb: [f32; 3]) -> f32 {
    0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]
}

pub(crate) fn scale_luminance(rgb: [f32; 3], old: f32, new: f32) -> [f32; 3] {
    if old <= 1.0e-6 {
        [new; 3]
    } else {
        let scale = new / old;
        [rgb[0] * scale, rgb[1] * scale, rgb[2] * scale]
    }
}

pub(crate) fn smoothstep(edge0: f32, edge1: f32, value: f32) -> f32 {
    let t = ((value - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub(crate) fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

pub(crate) const RGB_TO_XYZ: [[f32; 3]; 3] = [
    [0.412_456_4, 0.357_576_1, 0.180_437_5],
    [0.212_672_9, 0.715_152_2, 0.072_175],
    [0.019_333_9, 0.119_192, 0.950_304_1],
];
pub(crate) const XYZ_TO_RGB: [[f32; 3]; 3] = [
    [3.240_454_2, -1.537_138_5, -0.498_531_4],
    [-0.969_266, 1.876_010_8, 0.041_556],
    [0.055_643_4, -0.204_025_9, 1.057_225_2],
];
pub(crate) const BRADFORD: [[f32; 3]; 3] = [
    [0.8951, 0.2664, -0.1614],
    [-0.7502, 1.7135, 0.0367],
    [0.0389, -0.0685, 1.0296],
];
pub(crate) const BRADFORD_INV: [[f32; 3]; 3] = [
    [0.986_992_9, -0.147_054_3, 0.159_962_7],
    [0.432_305_3, 0.518_360_3, 0.049_291_2],
    [-0.008_528_7, 0.040_042_8, 0.968_486_7],
];
pub(crate) const D65_XYZ: [f32; 3] = [0.95047, 1.0, 1.08883];

pub(crate) fn mul3(matrix: [[f32; 3]; 3], vector: [f32; 3]) -> [f32; 3] {
    [
        matrix[0][0] * vector[0] + matrix[0][1] * vector[1] + matrix[0][2] * vector[2],
        matrix[1][0] * vector[0] + matrix[1][1] * vector[1] + matrix[1][2] * vector[2],
        matrix[2][0] * vector[0] + matrix[2][1] * vector[1] + matrix[2][2] * vector[2],
    ]
}

pub(crate) fn adaptation_gains(source_xyz: [f32; 3], target_xyz: [f32; 3]) -> [f32; 3] {
    let source = mul3(BRADFORD, source_xyz);
    let target = mul3(BRADFORD, target_xyz);
    [
        target[0] / source[0],
        target[1] / source[1],
        target[2] / source[2],
    ]
}

pub(crate) fn apply_bradford_gains(rgb: [f32; 3], gains: [f32; 3]) -> [f32; 3] {
    let xyz = mul3(RGB_TO_XYZ, rgb);
    let mut lms = mul3(BRADFORD, xyz);
    for c in 0..3 {
        lms[c] *= gains[c];
    }
    mul3(XYZ_TO_RGB, mul3(BRADFORD_INV, lms))
}

pub(crate) fn cct_white_xyz(kelvin: f64) -> [f32; 3] {
    let t = kelvin.clamp(1667.0, 25_000.0);
    let x = if t <= 4000.0 {
        -0.266_123_9e9 / t.powi(3) - 0.234_358e6 / t.powi(2) + 0.877_695_6e3 / t + 0.179_91
    } else {
        -3.025_846_9e9 / t.powi(3) + 2.107_037_9e6 / t.powi(2) + 0.222_634_7e3 / t + 0.240_39
    };
    let y = if t <= 2222.0 {
        -1.106_381_4 * x.powi(3) - 1.348_110_2 * x.powi(2) + 2.185_558_32 * x - 0.202_196_83
    } else if t <= 4000.0 {
        -0.954_947_6 * x.powi(3) - 1.374_185_93 * x.powi(2) + 2.091_370_15 * x - 0.167_488_67
    } else {
        3.081_758 * x.powi(3) - 5.873_386_7 * x.powi(2) + 3.751_129_97 * x - 0.370_014_83
    };
    [(x / y) as f32, 1.0, ((1.0 - x - y) / y) as f32]
}

pub(crate) fn splitmix64(mut value: u64) -> u64 {
    value = value.wrapping_add(0x9e3779b97f4a7c15);
    value = (value ^ (value >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94d049bb133111eb);
    value ^ (value >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Float colour transforms are asserted within one RGBA8 code value. The
    /// tolerance covers the final f32 transfer-function rounding only; alpha
    /// remains exact. Deterministic grain is asserted byte-for-byte.
    fn assert_rgba_close(actual: &[u8], expected: &[u8], tolerance: u8) {
        assert_eq!(actual.len(), expected.len());
        for (i, (&a, &e)) in actual.iter().zip(expected).enumerate() {
            assert!(
                a.abs_diff(e) <= tolerance,
                "byte {i}: actual {a}, expected {e}, tolerance {tolerance}"
            );
        }
    }

    #[test]
    fn operations_match_reference_pixels_with_one_code_value_tolerance() {
        let run = |mut rgba: Vec<u8>, op: fn(&mut [u8])| {
            op(&mut rgba);
            rgba
        };
        assert_rgba_close(
            &run(vec![64, 96, 128, 201], |b| fill_light(b, 0.5)),
            &[87, 129, 170, 201],
            1,
        );
        assert_rgba_close(
            &run(vec![180, 200, 220, 201], |b| highlights(b, 0.5)),
            &[183, 204, 224, 201],
            1,
        );
        assert_rgba_close(
            &run(vec![30, 50, 70, 201], |b| shadows(b, 0.5)),
            &[99, 150, 202, 201],
            1,
        );
        assert_rgba_close(
            &run(vec![128, 128, 128, 201], |b| color_temperature(b, 0.5)),
            &[138, 126, 116, 201],
            1,
        );
        let balance = neutral_balance_from_sample([180, 160, 140]);
        let mut neutral = vec![180, 160, 140, 201];
        neutral_balance(&mut neutral, balance);
        assert_rgba_close(&neutral, &[163, 163, 163, 201], 1);
        let mut sharp = vec![0, 0, 0, 255, 128, 128, 128, 255, 0, 0, 0, 255];
        sharpen(&mut sharp, 3, 1, 1.0);
        assert_rgba_close(&sharp, &[0, 0, 0, 255, 154, 154, 154, 255, 0, 0, 0, 255], 1);
        assert_rgba_close(
            &run(vec![64, 96, 128, 201], |b| sepia(b, 1.0)),
            &[105, 88, 67, 201],
            1,
        );
        assert_rgba_close(
            &run(vec![64, 96, 128, 201], |b| tint(b, [40, 120, 220], 1.0)),
            &[94, 99, 112, 201],
            1,
        );
        assert_rgba_close(
            &run(vec![200, 60, 60, 201], |b| {
                filtered_bw(b, [220, 50, 40], 1.0)
            }),
            &[156, 156, 156, 201],
            1,
        );
        assert_rgba_close(
            &run(vec![60, 60, 200, 201], |b| {
                filtered_bw(b, [220, 50, 40], 1.0)
            }),
            &[73, 73, 73, 201],
            1,
        );
        assert_rgba_close(
            &run(vec![60, 60, 200, 201], |b| {
                filtered_bw(b, [50, 90, 210], 1.0)
            }),
            &[108, 108, 108, 201],
            1,
        );
        assert_rgba_close(
            &run(vec![64, 96, 128, 201], |b| {
                filtered_bw(b, [220, 50, 40], 0.5)
            }),
            &[74, 90, 108, 201],
            1,
        );
        let mut grain = vec![64, 96, 128, 201, 180, 160, 140, 199];
        // Regenerated when the grain stopped hashing its input buffer: the same
        // seed and source id now give this field regardless of what came before it.
        film_grain(&mut grain, 2, 1, 0.5, 0x1234_5678, 7);
        assert_eq!(grain, [37, 82, 119, 201, 171, 149, 127, 199]);
    }

    #[test]
    fn every_neutral_parameter_is_a_byte_exact_no_op() {
        let source = vec![23, 91, 177, 201, 241, 133, 17, 99];
        let mut cases = Vec::new();
        let mut b = source.clone();
        fill_light(&mut b, 0.0);
        cases.push(b);
        let mut b = source.clone();
        highlights(&mut b, 0.0);
        cases.push(b);
        let mut b = source.clone();
        shadows(&mut b, 0.0);
        cases.push(b);
        let mut b = source.clone();
        color_temperature(&mut b, 0.0);
        cases.push(b);
        let mut b = source.clone();
        neutral_balance(&mut b, NeutralBalance::IDENTITY);
        cases.push(b);
        let mut b = source.clone();
        sharpen(&mut b, 2, 1, 0.0);
        cases.push(b);
        let mut b = source.clone();
        sepia(&mut b, 0.0);
        cases.push(b);
        let mut b = source.clone();
        filtered_bw(&mut b, [220, 50, 40], 0.0);
        cases.push(b);
        let mut b = source.clone();
        focal_bw(&mut b, 2, Band::whole(1), 0.0, 0.3, 0.5, [0.5, 0.5]);
        cases.push(b);
        let mut b = source.clone();
        soft_focus(&mut b, 2, 1, 0.0, 0.3, 0.5, [0.5, 0.5]);
        cases.push(b);
        let mut b = source.clone();
        glow(&mut b, 2, 1, 0.0, 0.5);
        cases.push(b);
        let mut b = source.clone();
        graduated_tint(
            &mut b,
            2,
            Band::whole(1),
            [123, 180, 216],
            0.0,
            0.5,
            0.25,
            0.5,
        );
        cases.push(b);
        let mut b = source.clone();
        tint(&mut b, [40, 120, 220], 0.0);
        cases.push(b);
        let mut b = source.clone();
        film_grain(&mut b, 2, 1, 0.0, 42, 7);
        cases.push(b);
        for output in cases {
            assert_eq!(output, source);
        }
    }

    #[test]
    fn film_grain_repeats_exactly_for_the_same_seed_and_photo() {
        let source = [64, 96, 128, 255].repeat(16);
        let mut first = source.clone();
        let mut second = source;
        film_grain(&mut first, 4, 4, 0.7, 9988, 11);
        film_grain(&mut second, 4, 4, 0.7, 9988, 11);
        assert_eq!(first, second);
    }

    #[test]
    fn filtered_bw_repeats_exactly_and_keeps_grey_neutral() {
        let source: Vec<u8> = (0..16 * 16 * 4)
            .map(|i| {
                if i % 4 == 3 {
                    201
                } else {
                    (i * 37 % 251) as u8
                }
            })
            .collect();
        let mut first = source.clone();
        let mut second = source;
        filtered_bw(&mut first, [220, 50, 40], 0.8);
        filtered_bw(&mut second, [220, 50, 40], 0.8);
        assert_eq!(first, second);

        let mut grey = vec![128, 128, 128, 201];
        filtered_bw(&mut grey, [220, 50, 40], 1.0);
        assert_rgba_close(&grey, &[128, 128, 128, 201], 1);
        assert_eq!(grey[3], 201);

        let mut red = vec![200, 60, 60, 255];
        let mut blue = vec![60, 60, 200, 255];
        filtered_bw(&mut red, [220, 50, 40], 1.0);
        filtered_bw(&mut blue, [220, 50, 40], 1.0);
        assert!(red[0] > blue[0], "a red filter must lighten red over blue");
        // Full strength is a true grey, not three channels within a code value.
        for px in [&red, &blue] {
            assert_eq!(px[0], px[1]);
            assert_eq!(px[1], px[2]);
        }
    }

    fn varied_rgba(pixels: usize) -> Vec<u8> {
        (0..pixels * 4)
            .map(|i| {
                if i % 4 == 3 {
                    201
                } else {
                    (i * 37 % 251) as u8
                }
            })
            .collect()
    }

    #[test]
    fn focal_bw_keeps_the_centre_and_greys_the_corner() {
        let mut source = Vec::new();
        for i in 0..25u32 {
            let alpha = if i % 2 == 0 { 201 } else { 90 };
            source.extend_from_slice(&[
                (40 + i * 7) as u8,
                (200 - i * 5) as u8,
                (20 + i * 3) as u8,
                alpha,
            ]);
        }
        let mut out = source.clone();
        focal_bw(&mut out, 5, Band::whole(5), 1.0, 0.2, 0.8, [0.5, 0.5]);
        let at = |x: usize, y: usize| (y * 5 + x) * 4;
        let c = at(2, 2);
        assert_eq!(out[c..c + 4], source[c..c + 4]);
        let k = at(0, 0);
        assert_eq!(out[k], out[k + 1]);
        assert_eq!(out[k + 1], out[k + 2]);
        let y = luminance([
            srgb_to_linear(source[k]),
            srgb_to_linear(source[k + 1]),
            srgb_to_linear(source[k + 2]),
        ]);
        let grey = linear_to_srgb(y);
        assert_rgba_close(&out[k..k + 4], &[grey, grey, grey, source[k + 3]], 1);
        for (a, b) in out.as_chunks::<4>().0.iter().zip(source.as_chunks::<4>().0) {
            assert_eq!(a[3], b[3]);
        }
    }

    #[test]
    fn focal_bw_repeats_exactly_through_the_feather() {
        let source = varied_rgba(16 * 16);
        let mut first = source.clone();
        let mut second = source.clone();
        focal_bw(&mut first, 16, Band::whole(16), 0.7, 0.3, 0.5, [0.4, 0.6]);
        focal_bw(&mut second, 16, Band::whole(16), 0.7, 0.3, 0.5, [0.4, 0.6]);
        assert_eq!(first, second);
        assert_ne!(first, source);
    }

    #[test]
    fn focal_bw_in_row_bands_matches_the_whole_image() {
        let source = varied_rgba(16 * 16);
        let mut whole = source.clone();
        focal_bw(&mut whole, 16, Band::whole(16), 0.7, 0.3, 0.5, [0.4, 0.6]);
        let mut banded = source;
        for (i, chunk) in banded.chunks_mut(3 * 16 * 4).enumerate() {
            let band = Band {
                top: i as u32 * 3,
                full_height: 16,
            };
            focal_bw(chunk, 16, band, 0.7, 0.3, 0.5, [0.4, 0.6]);
        }
        assert_eq!(whole, banded);
    }

    /// Deterministic non-flat plane from a small integer hash.
    fn hashed_plane(width: usize, height: usize) -> Vec<[f32; 3]> {
        (0..width * height)
            .map(|i| {
                let f = |k: usize| ((i * 2_654_435_761 + k * 40_503) % 1009) as f32 / 1008.0;
                [f(1), f(2), f(3)]
            })
            .collect()
    }

    /// Naive 2D box mean with clamp-to-edge indexing, in f64.
    fn naive_box(plane: &[[f64; 3]], w: usize, h: usize, r: usize) -> Vec<[f64; 3]> {
        let n = (2 * r + 1) as f64;
        let mut out = Vec::with_capacity(w * h);
        for y in 0..h as isize {
            for x in 0..w as isize {
                let mut sum = [0.0f64; 3];
                for dy in -(r as isize)..=r as isize {
                    for dx in -(r as isize)..=r as isize {
                        let sx = (x + dx).clamp(0, w as isize - 1) as usize;
                        let sy = (y + dy).clamp(0, h as isize - 1) as usize;
                        for c in 0..3 {
                            sum[c] += plane[sy * w + sx][c];
                        }
                    }
                }
                out.push([sum[0] / n / n, sum[1] / n / n, sum[2] / n / n]);
            }
        }
        out
    }

    fn lin64(v: u8) -> f64 {
        let x = v as f64 / 255.0;
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    }

    fn enc64(v: f64) -> u8 {
        let v = v.clamp(0.0, 1.0);
        let x = if v <= 0.003_130_8 {
            12.92 * v
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        };
        (x * 255.0).round().clamp(0.0, 255.0) as u8
    }

    fn smooth64(e0: f64, e1: f64, v: f64) -> f64 {
        let t = ((v - e0) / (e1 - e0)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    fn impulse_5x5() -> Vec<u8> {
        let mut buf = [32, 32, 32, 255].repeat(25);
        buf[12 * 4..12 * 4 + 3].copy_from_slice(&[240, 240, 240]);
        buf
    }

    #[test]
    fn box_blur_matches_a_naive_clamped_average() {
        let (w, h) = (48, 44);
        for radius in [1, 20] {
            let mut plane = hashed_plane(w, h);
            let reference: Vec<[f64; 3]> = plane
                .iter()
                .map(|p| [p[0] as f64, p[1] as f64, p[2] as f64])
                .collect();
            let expected = naive_box(&reference, w, h, radius);
            let mut scratch = vec![[0.0; 3]; w * h];
            box_blur(&mut plane, w, h, radius, &mut scratch);
            for (a, e) in plane.iter().zip(&expected) {
                for c in 0..3 {
                    assert!((a[c] as f64 - e[c]).abs() < 1e-4, "r {radius}: {a:?} {e:?}");
                }
            }
        }
    }

    #[test]
    fn box_blur_keeps_a_flat_field_flat() {
        for radius in [1, 20] {
            let mut plane = vec![[0.37f32, 0.5, 0.91]; 48 * 44];
            let mut scratch = vec![[0.0; 3]; 48 * 44];
            box_blur(&mut plane, 48, 44, radius, &mut scratch);
            for p in &plane {
                for (c, v) in [0.37f32, 0.5, 0.91].into_iter().enumerate() {
                    assert!((p[c] - v).abs() < 1e-6);
                }
            }
        }
    }

    #[test]
    fn soft_focus_blurs_the_corner_and_keeps_the_centre() {
        let source = impulse_5x5();
        let mut out = source.clone();
        soft_focus(&mut out, 5, 5, 1.0, 0.2, 0.8, [0.5, 0.5]);
        let c = 12 * 4;
        assert_eq!(out[c..c + 4], source[c..c + 4]);

        let mut plane: Vec<[f64; 3]> = source
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| [lin64(p[0]), lin64(p[1]), lin64(p[2])])
            .collect();
        let orig = plane[0];
        for _ in 0..3 {
            plane = naive_box(&plane, 5, 5, 1);
        }
        let d = 2.0f64.hypot(2.0) / 2.5;
        let m = smooth64(0.2, 0.2 + 0.12, d);
        let want: Vec<u8> = (0..3)
            .map(|c| enc64(orig[c] + (plane[0][c] - orig[c]) * m))
            .collect();
        assert_rgba_close(&out[..4], &[want[0], want[1], want[2], 255], 1);
        assert_ne!(out[0], 32);
        for px in out.as_chunks::<4>().0 {
            assert_eq!(px[3], 255);
        }
    }

    #[test]
    fn glow_brightens_neighbours_of_a_bright_pixel() {
        let source = impulse_5x5();
        let mut out = source.clone();
        glow(&mut out, 5, 5, 1.0, 0.35);

        let lin: Vec<[f64; 3]> = source
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| [lin64(p[0]), lin64(p[1]), lin64(p[2])])
            .collect();
        let mut bright: Vec<[f64; 3]> = lin
            .iter()
            .map(|p| {
                let y = 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2];
                [p[0] * y, p[1] * y, p[2] * y]
            })
            .collect();
        for _ in 0..3 {
            bright = naive_box(&bright, 5, 5, 1);
        }
        for i in [12, 13, 0] {
            let want = enc64(1.0 - (1.0 - lin[i][0]) * (1.0 - bright[i][0]));
            assert_rgba_close(&out[i * 4..i * 4 + 4], &[want, want, want, 255], 1);
        }
        assert!(out[13 * 4] > 32);
        assert!(out[12 * 4] >= 240);
        for px in out.as_chunks::<4>().0 {
            assert_eq!(px[3], 255);
        }
    }

    #[test]
    fn soft_focus_and_glow_repeat_exactly() {
        let source = varied_rgba(16 * 16);
        let mut a = source.clone();
        let mut b = source.clone();
        soft_focus(&mut a, 16, 16, 0.7, 0.3, 0.5, [0.4, 0.6]);
        soft_focus(&mut b, 16, 16, 0.7, 0.3, 0.5, [0.4, 0.6]);
        assert_eq!(a, b);
        assert_ne!(a, source);
        let mut a = source.clone();
        let mut b = source.clone();
        glow(&mut a, 16, 16, 0.6, 0.5);
        glow(&mut b, 16, 16, 0.6, 0.5);
        assert_eq!(a, b);
        assert_ne!(a, source);
    }

    #[test]
    fn graduated_tint_darkens_and_tints_the_top_and_leaves_the_bottom() {
        let source: Vec<u8> = vec![
            200, 90, 40, 201, //
            60, 150, 220, 201, //
            180, 170, 30, 201, //
            90, 20, 160, 201,
        ];
        let mut out = source.clone();
        let colour = [123, 180, 216];
        graduated_tint(&mut out, 1, Band::whole(4), colour, 1.0, 0.5, 0.25, 0.5);
        let lin = |p: &[u8]| {
            [
                srgb_to_linear(p[0]),
                srgb_to_linear(p[1]),
                srgb_to_linear(p[2]),
            ]
        };
        let (before, after) = (lin(&source[0..4]), lin(&out[0..4]));
        assert!(luminance(after) < luminance(before));
        assert!(after[2] / after[0] > before[2] / before[0]);
        // Row 2 sits exactly on the feather edge, row 3 is past it.
        assert_eq!(out[8..16], source[8..16]);
        for i in 0..4 {
            assert_eq!(out[i * 4 + 3], 201);
        }
    }

    #[test]
    fn graduated_tint_repeats_exactly_through_the_feather() {
        let source = varied_rgba(16 * 16);
        let c = [123, 180, 216];
        let mut first = source.clone();
        let mut second = source.clone();
        graduated_tint(&mut first, 16, Band::whole(16), c, 0.8, 0.5, 0.6, 0.5);
        graduated_tint(&mut second, 16, Band::whole(16), c, 0.8, 0.5, 0.6, 0.5);
        assert_eq!(first, second);
        assert_ne!(first, source);
    }

    #[test]
    fn graduated_tint_in_row_bands_matches_the_whole_image() {
        let source = varied_rgba(16 * 16);
        let c = [123, 180, 216];
        let mut whole = source.clone();
        graduated_tint(&mut whole, 16, Band::whole(16), c, 0.8, 0.5, 1.0, 0.5);
        let mut banded = source;
        for (i, chunk) in banded.chunks_mut(3 * 16 * 4).enumerate() {
            let band = Band {
                top: i as u32 * 3,
                full_height: 16,
            };
            graduated_tint(chunk, 16, band, c, 0.8, 0.5, 1.0, 0.5);
        }
        assert_eq!(whole, banded);
    }

    #[test]
    fn neutral_picker_is_pure_bounded_and_neutralises_its_sample() {
        let first = neutral_balance_from_sample([180, 160, 140]);
        let second = neutral_balance_from_sample([180, 160, 140]);
        assert_eq!(first, second);
        for gain in [first.l, first.m, first.s] {
            assert!((0.25..=4.0).contains(&gain));
        }
        assert_eq!(
            neutral_balance_from_sample([128, 128, 128]),
            NeutralBalance::IDENTITY
        );
    }

    #[test]
    fn neutral_balance_from_linear_matches_the_byte_picker() {
        let sample = [180u8, 160, 140];
        let linear = [
            srgb_to_linear(180),
            srgb_to_linear(160),
            srgb_to_linear(140),
        ];
        assert_eq!(
            neutral_balance_from_sample(sample),
            neutral_balance_from_linear(linear)
        );
    }

    #[test]
    fn levels_identity_is_exact_and_stretch_is_cast_free() {
        let src = varied_rgba(64);
        let mut a = src.clone();
        levels(&mut a, 0.0, 1.0);
        assert_eq!(a, src);
        let mut grey = vec![128u8, 128, 128, 77];
        levels(&mut grey, 0.1, 0.6);
        assert_eq!(grey[0], grey[1]);
        assert_eq!(grey[1], grey[2]);
        assert_eq!(grey[3], 77);
    }

    #[test]
    fn auto_levels_none_on_flat_and_full_range() {
        let flat: Vec<u8> = (0..400).flat_map(|_| [128u8, 128, 128, 255]).collect();
        assert_eq!(auto_levels(&flat), None);
        assert_eq!(auto_levels(&[]), None);
        assert_eq!(auto_levels(&[10, 10, 10, 0]), None);
    }

    #[test]
    fn red_eye_zero_strength_and_no_regions_are_exact_noops() {
        let src = varied_rgba(64);
        let mut a = src.clone();
        red_eye(&mut a, 8, Band::whole(8), 0.0, &[[0.0, 0.0, 1.0, 1.0]]);
        red_eye(&mut a, 8, Band::whole(8), 1.0, &[]);
        assert_eq!(a, src);
    }

    #[test]
    fn red_eye_ratio_thresholds_have_margin() {
        let ratio =
            |c: [u8; 3]| srgb_to_linear(c[0]) / srgb_to_linear(c[1]).max(srgb_to_linear(c[2]));
        assert!(ratio([220, 170, 140]) < RED_EYE_RATIO_LO - 1.0);
        assert!(ratio([230, 150, 120]) < RED_EYE_RATIO_LO - 1.0);
        assert!(ratio([200, 30, 30]) > RED_EYE_RATIO_HI * 2.0);
    }
}
