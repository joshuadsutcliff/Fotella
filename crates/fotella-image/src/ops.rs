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

/// Gains for a neutral-colour correction. In render versions 1 to 3 they are
/// Bradford LMS gains on linear light; in the Picasa-parity versions 4 and 5
/// they are Picasa's cone gains (`neutral_balance_with`, [`auto_color`]).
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

/// Strength, low-key exponent and highlight-protection exponent of the
/// Picasa-parity fill light: `target = y + amount * K * y^P * (1 - y)^R`.
const FILL_LIGHT_PARITY_K: f32 = 2.35;
const FILL_LIGHT_PARITY_P: f32 = 0.75;
const FILL_LIGHT_PARITY_R: f32 = 2.0;

/// Fill light with Picasa parity: the one parity function, shared by the byte
/// ([`fill_light_with`]) and float (`float::tone::fill_light_parity`) dispatches.
///
/// Same luminance-scaling structure as [`fill_light_rgb`] with a re-fitted curve.
/// Picasa's `fill` lifts the 1024x768 test photo by [+38.5, +37.8, +21.9] levels
/// at 0.514019; the earlier curve (0.65 * sqrt(y)) reached about 20 percent less.
/// A per-channel encoded-value curve was tried and fits worse (see the tests'
/// notes); this curve gives per-channel means within 1.5 levels and a pixel MAD
/// of about 3.6 against Picasa's output at a slider of 0.51. Zero is an exact
/// no-op. [`fill_light_rgb`] stays the kernel for render versions 1 to 3.
pub(crate) fn fill_light_parity_rgb(rgb: [f32; 3], amount: f32) -> [f32; 3] {
    let y = luminance(rgb);
    let target = y + amount
        * FILL_LIGHT_PARITY_K
        * y.max(0.0).powf(FILL_LIGHT_PARITY_P)
        * (1.0 - y).powf(FILL_LIGHT_PARITY_R);
    scale_luminance(rgb, y, target)
}

/// [`fill_light`], or with `parity` the Picasa-parity kernel (render version 4).
pub fn fill_light_with(buf: &mut [u8], amount: f32, parity: bool) {
    if !parity {
        return fill_light(buf, amount);
    }
    if amount == 0.0 {
        return;
    }
    map_linear_rgb(buf, |rgb| fill_light_parity_rgb(rgb, amount));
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

/// Highest white-point shift the Picasa-parity highlights control reaches.
/// Keeps `1 - amount` away from zero at a slider of 1.
const HIGHLIGHTS_PARITY_MAX: f32 = 0.99;

/// Highlights with Picasa parity: the one parity function, shared by the byte
/// ([`highlights_with`]) and float (`float::tone::highlights_parity`) dispatches.
///
/// A positive `amount` is a white-point control on the sRGB-encoded channels:
/// `e' = min(1, e / (1 - amount))`, per channel. Picasa's `finetune2` highlights
/// brighten a dark landscape, which the luminance-masked kernel cannot do
/// because its mask is zero below mid-key. Fitted on the 1024x768 test photo:
/// at 0.244211 the mean change per channel is within one level of Picasa's and
/// the pixel MAD against Picasa's output is about 1. A negative `amount`
/// darkens the bright end with the luminance kernel. Zero is an exact no-op.
/// [`highlights_rgb`] stays the kernel for render versions 1 to 3.
pub(crate) fn highlights_parity_rgb(rgb: [f32; 3], amount: f32) -> [f32; 3] {
    if amount == 0.0 {
        return rgb;
    }
    if amount < 0.0 {
        return highlights_rgb(rgb, amount);
    }
    let scale = 1.0 / (1.0 - amount.min(HIGHLIGHTS_PARITY_MAX));
    rgb.map(|v| {
        if v <= 0.0 {
            v
        } else {
            let e = if v <= 0.003_130_8 {
                12.92 * v
            } else {
                1.055 * v.powf(1.0 / 2.4) - 0.055
            };
            let e = (e * scale).min(1.0);
            if e <= 0.040_45 {
                e / 12.92
            } else {
                ((e + 0.055) / 1.055).powf(2.4)
            }
        }
    })
}

/// [`highlights`], or with `parity` the Picasa-parity kernel (render version 4).
pub fn highlights_with(buf: &mut [u8], amount: f32, parity: bool) {
    if !parity {
        return highlights(buf, amount);
    }
    if amount == 0.0 {
        return;
    }
    map_linear_rgb(buf, |rgb| highlights_parity_rgb(rgb, amount));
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

/// Shadows with Picasa parity: the one parity function, shared by the byte
/// ([`shadows_with`]) and float (`float::tone::shadows_parity`) dispatches.
///
/// A positive `amount` is a black-point control on the sRGB-encoded channels:
/// `e' = max(0, (e - amount) / (1 - amount))`, per channel. Picasa's black
/// point is the slider itself (255 * s levels) at every measured value up to 1,
/// where every pixel is 0, so `amount >= 1` returns black without dividing by
/// zero. Evidence: Picasa 3.9 `finetune2` exports at s = 0.25 to 1.00 on a
/// ramp, a high-key photo and a neutral-cast holdout (closeout-refs-2026-11-16
/// and shadows-colortemp-2026-11-16 RESULTS.md, PicasaToolchain dossier). A
/// negative `amount` opens the shadows with the luminance kernel at `-amount`.
/// Zero is an exact no-op. [`shadows_rgb`] stays the kernel for render versions 1 to 3.
pub(crate) fn shadows_parity_rgb(rgb: [f32; 3], amount: f32) -> [f32; 3] {
    if amount == 0.0 {
        return rgb;
    }
    if amount < 0.0 {
        return shadows_rgb(rgb, -amount);
    }
    if amount >= 1.0 {
        return [0.0; 3];
    }
    let black = amount;
    let scale = 1.0 / (1.0 - black);
    rgb.map(|v| {
        if v <= 0.0 {
            v
        } else {
            let e = if v <= 0.003_130_8 {
                12.92 * v
            } else {
                1.055 * v.powf(1.0 / 2.4) - 0.055
            };
            let e = ((e - black) * scale).max(0.0);
            if e <= 0.040_45 {
                e / 12.92
            } else {
                ((e + 0.055) / 1.055).powf(2.4)
            }
        }
    })
}

/// [`shadows`], or with `parity` the Picasa-parity kernel (render version 4).
pub fn shadows_with(buf: &mut [u8], amount: f32, parity: bool) {
    if !parity {
        return shadows(buf, amount);
    }
    if amount == 0.0 {
        return;
    }
    map_linear_rgb(buf, |rgb| shadows_parity_rgb(rgb, amount));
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
    adaptation_gains(D65_XYZ, cct_white_xyz(color_temperature_kelvin(amount)))
}

/// Target colour temperature of the slider: 6504 K at zero, 4000 K at 1 and
/// 10000 K at -1.
fn color_temperature_kelvin(amount: f32) -> f64 {
    let kelvin = if amount > 0.0 {
        6504.0 - amount * 2504.0
    } else {
        6504.0 + (-amount) * 3496.0
    };
    kelvin as f64
}

/// Picasa-parity colour temperature: a per-channel gain on the sRGB-encoded
/// value, `e' = min(1, g_c(t) * e)`, with `ln g_c = C0 + poly(t)`. `C0` is one
/// offset shared by both sides because Picasa has a step next to zero: exact 0
/// is a no-op, and +0.01 and -0.01 render pixel-identical. The warm side (t > 0)
/// is a quadratic, the cool side (t < 0) a cubic. Columns are R, G, B.
///
/// Fitted to Picasa 3.9 `finetune2` exports (test1, a synthetic ramp and a
/// high-key photo; a neutral-cast photo held out), rendered from the source
/// file. Evidence and residuals: PicasaToolchain dossier-2026-11-11/editeval/
/// retest-2026-11-15/{shadows-colortemp,closeout-refs}-2026-11-16/RESULTS.md.
/// The cool end (t <= -0.5) has cross-channel coupling a diagonal gain cannot
/// fit (holdout per-channel mean error up to 4.9 at t = -1), so beyond the step
/// the cool side is the affine map [`CT_PARITY_COOL_AFFINE`]; [`CT_PARITY_COOL`]
/// now only sets the shared step.
const CT_PARITY_C0: [f32; 3] = [-0.017_415, 0.003_275, -0.015_688];
const CT_PARITY_WARM: [[f32; 3]; 2] = [
    [0.109_974, -0.006_630, -0.215_123],
    [-0.036_820, -0.001_885, 0.062_667],
];
const CT_PARITY_COOL: [[f32; 3]; 3] = [
    [0.267_289, -0.048_760, -0.389_035],
    [0.455_960, -0.108_247, -0.408_067],
    [0.608_227, -0.165_380, -0.674_852],
];
/// Below this magnitude Picasa renders one constant step (+0.01 and -0.01 are
/// pixel-identical), so the gain is the same for both signs.
const CT_PARITY_DEAD_ZONE: f32 = 0.01;

fn ct_parity_poly(t: f32, c: usize) -> f32 {
    if t > 0.0 {
        CT_PARITY_WARM[0][c] * t + CT_PARITY_WARM[1][c] * t * t
    } else {
        CT_PARITY_COOL[0][c] * t + CT_PARITY_COOL[1][c] * t * t + CT_PARITY_COOL[2][c] * t * t * t
    }
}

/// Encoded per-channel gains for the Picasa-parity colour temperature: the
/// warm side and the step next to zero. The cool side beyond the step is the
/// matrix of [`color_temperature_parity_kernel`]; this function's cool branch
/// (the earlier diagonal fit, [`CT_PARITY_COOL`]) now only fixes the shared
/// step. Exactly 1 at zero; the same step for every `|amount|` below
/// [`CT_PARITY_DEAD_ZONE`]. [`color_temperature_gains`] stays the kernel for
/// render versions 1 to 3.
pub(crate) fn color_temperature_parity_gains(amount: f32) -> [f32; 3] {
    if amount == 0.0 {
        return [1.0; 3];
    }
    let mut gains = [1.0; 3];
    for (c, gain) in gains.iter_mut().enumerate() {
        let poly = if amount.abs() < CT_PARITY_DEAD_ZONE {
            0.5 * (ct_parity_poly(CT_PARITY_DEAD_ZONE, c) + ct_parity_poly(-CT_PARITY_DEAD_ZONE, c))
        } else {
            ct_parity_poly(amount, c)
        };
        *gain = (CT_PARITY_C0[c] + poly).exp();
    }
    gains
}

/// Cool-side colour temperature (`amount <= -CT_PARITY_DEAD_ZONE`): an affine
/// map of the sRGB-encoded value, `e'_c = clamp(sum_j M[c][j] e_j + o_c, 0, 1)`,
/// with `M = diag(step gains) + sum_k u^k A_k`, `o = sum_k u^k b_k` and
/// `u = amount + CT_PARITY_DEAD_ZONE` (k = 1..3). Rows are output R, G, B; each
/// row is `[from R, from G, from B, offset]`. At `u = 0` the map is the step
/// exactly (diagonal, no offset), so -0.01 renders the same step as +-0.009.
///
/// Why a matrix: Picasa's cool end mixes channels. Its t = -1 ramp export maps
/// pure red 255 to R 205 (grey 255 to R 155), pure green 128 to B 19, pure
/// blue 128 to G 11, so a diagonal gain cannot fit both grey and colour.
/// Fitted jointly over every cool export of test1 (t = -1 to -0.02), the
/// synthetic ramp and the high-key photo, rendered from the source file, with
/// clipped targets excluded; the neutral-cast photo held out. Holdout
/// per-channel mean error is at most 0.68 at every measured t in [-1, -0.01]
/// (was 4.86 at t = -1 with the diagonal gain). Evidence: Fotella round 2,
/// logs-1p0-round2-2026-11-16/34-colour/FINDINGS.md and ct_fit_deg3.out.
const CT_PARITY_COOL_AFFINE: [[[f32; 4]; 3]; 3] = [
    [
        [0.115_667, -0.040_522, 0.107_375, 0.015_363],
        [-0.005_726, -0.019_335, -0.018_596, 0.005_522],
        [0.070_233, -0.080_624, -0.320_789, -0.010_267],
    ],
    [
        [0.000_331, -0.005_819, 0.117_354, 0.030_846],
        [0.017_457, -0.081_386, 0.002_680, 0.003_745],
        [0.256_187, -0.146_523, -0.321_500, -0.073_045],
    ],
    [
        [0.061_569, 0.013_388, 0.229_434, 0.018_503],
        [0.017_281, -0.095_053, -0.068_248, -0.000_070],
        [0.212_635, -0.200_226, -0.823_517, -0.066_214],
    ],
];

/// The Picasa-parity colour temperature for one slider value, computed once
/// per call: per-channel encoded gains (warm side and the step), or the
/// cool-side encoded affine map.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum CtParity {
    /// `e'_c = min(1, g_c * e_c)`.
    Gains([f32; 3]),
    /// `e'_c = clamp(M[c][0] e_R + M[c][1] e_G + M[c][2] e_B + M[c][3], 0, 1)`.
    Affine([[f32; 4]; 3]),
}

impl CtParity {
    /// Every number of the kernel, for finiteness checks.
    pub(crate) fn coefficients(&self) -> Vec<f32> {
        match self {
            Self::Gains(g) => g.to_vec(),
            Self::Affine(m) => m.iter().flatten().copied().collect(),
        }
    }
}

/// The one parity function, shared by the byte ([`color_temperature_with`])
/// and float (`float::tone::color_temperature_parity`) dispatches.
pub(crate) fn color_temperature_parity_kernel(amount: f32) -> CtParity {
    if amount > -CT_PARITY_DEAD_ZONE {
        return CtParity::Gains(color_temperature_parity_gains(amount));
    }
    let step = color_temperature_parity_gains(-0.5 * CT_PARITY_DEAD_ZONE);
    let u = amount + CT_PARITY_DEAD_ZONE;
    let mut m = [[0.0f32; 4]; 3];
    for (c, row) in m.iter_mut().enumerate() {
        row[c] = step[c];
        let mut uk = 1.0f32;
        for a in CT_PARITY_COOL_AFFINE {
            uk *= u;
            for j in 0..4 {
                row[j] += uk * a[c][j];
            }
        }
    }
    CtParity::Affine(m)
}

fn ct_encode(v: f32) -> f32 {
    if v <= 0.003_130_8 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

fn ct_decode(e: f32) -> f32 {
    if e <= 0.040_45 {
        e / 12.92
    } else {
        ((e + 0.055) / 1.055).powf(2.4)
    }
}

/// Apply a [`CtParity`] kernel to one linear-light pixel: encode, map, clamp,
/// decode. With gains, a channel at or below 0 is left as it is (the warm side
/// and the step, unchanged from render version 4's first kernel). The affine
/// map reads every channel (a negative one as 0), because cross terms reach
/// channels that are 0 in the input.
pub(crate) fn color_temperature_parity_rgb(rgb: [f32; 3], kernel: &CtParity) -> [f32; 3] {
    match kernel {
        CtParity::Gains(gains) => {
            let mut out = rgb;
            for c in 0..3 {
                let v = rgb[c];
                if v <= 0.0 {
                    continue;
                }
                out[c] = ct_decode((ct_encode(v) * gains[c]).min(1.0));
            }
            out
        }
        CtParity::Affine(m) => {
            let e = rgb.map(|v| if v <= 0.0 { 0.0 } else { ct_encode(v) });
            let mut out = [0.0f32; 3];
            for c in 0..3 {
                let x = m[c][0] * e[0] + m[c][1] * e[1] + m[c][2] * e[2] + m[c][3];
                out[c] = ct_decode(x.clamp(0.0, 1.0));
            }
            out
        }
    }
}

/// [`color_temperature`], or with `parity` the Picasa-parity kernel (render versions 4 and 5).
pub fn color_temperature_with(buf: &mut [u8], amount: f32, parity: bool) {
    if !parity {
        return color_temperature(buf, amount);
    }
    if amount == 0.0 {
        return;
    }
    let kernel = color_temperature_parity_kernel(amount);
    map_linear_rgb(buf, |rgb| color_temperature_parity_rgb(rgb, &kernel));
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

/// Per-channel gain on the encoded luma of the Picasa-parity sepia.
const SEPIA_PARITY_GAIN: [f32; 3] = [0.838, 0.868, 0.888];
/// Per-channel lift of the Picasa-parity sepia, in encoded units.
const SEPIA_PARITY_LIFT: [f32; 3] = [0.203, 0.132, 0.073];

/// Sepia with Picasa parity: the one parity function, shared by the byte
/// ([`sepia_with`]), float (`float::effects::sepia_parity`) and tiled dispatches.
///
/// Picasa's `sepia=1` is a raised, faded, warm look: every channel lifts, not
/// only red. Fitted on the 1024x768 test photo, per channel the output is
/// `clamp(g * e_luma + k)` on the sRGB-encoded values, where `e_luma` is the
/// encoded Rec.709 luminance, `g = [0.838, 0.868, 0.888]` and
/// `k = [0.203, 0.132, 0.073]`. Against Picasa's output the mean change per
/// channel is within 0.1 levels and the pixel MAD is about 3.1. `amount` blends
/// the result with the original in linear light. [`sepia_rgb`] stays the kernel
/// for render versions 1 to 3.
pub(crate) fn sepia_parity_rgb(rgb: [f32; 3], amount: f32) -> [f32; 3] {
    let y = encode_unit(luminance(rgb).clamp(0.0, 1.0));
    let out = [0, 1, 2]
        .map(|c| decode_unit((SEPIA_PARITY_GAIN[c] * y + SEPIA_PARITY_LIFT[c]).clamp(0.0, 1.0)));
    lerp3(rgb, out, amount)
}

/// [`sepia`], or with `parity` the Picasa-parity kernel (render version 4).
pub fn sepia_with(buf: &mut [u8], amount: f32, parity: bool) {
    if !parity {
        return sepia(buf, amount);
    }
    if amount == 0.0 {
        return;
    }
    map_linear_rgb(buf, |rgb| sepia_parity_rgb(rgb, amount));
}

/// Per-channel gain of the Picasa-parity Warmify, on the encoded channel.
const WARMIFY_GAIN: [f32; 3] = [0.9227, 0.8858, 0.8627];
/// Per-channel offset of the Picasa-parity Warmify, in encoded units.
const WARMIFY_OFFSET: [f32; 3] = [0.0504, 0.0035, -0.0100];

/// Warmify, fitted to Picasa's `warm=1`: the one function shared by the byte
/// ([`warmify`]), float (`float::effects::warmify`) and tiled dispatches.
///
/// Fitted on the 1024x768 test photo, each channel of the output is
/// `clamp(g * e + k)` on that channel's own sRGB-encoded value `e`, with
/// `g = [0.9227, 0.8858, 0.8627]` and `k = [0.0504, 0.0035, -0.0100]`: red
/// lifts, green and blue fall, and the picture keeps its colour. Against
/// Picasa's output the mean change per channel is within 0.3 levels and the
/// pixel MAD is about 3.3. `amount` blends the result with the original in
/// linear light; zero is the identity.
pub(crate) fn warmify_rgb(rgb: [f32; 3], amount: f32) -> [f32; 3] {
    let out = [0, 1, 2].map(|c| {
        let e = encode_unit(rgb[c].clamp(0.0, 1.0));
        decode_unit((WARMIFY_GAIN[c] * e + WARMIFY_OFFSET[c]).clamp(0.0, 1.0))
    });
    lerp3(rgb, out, amount)
}

/// Warmify, Picasa's warm tone. `amount` is expected in `[0, 1]`; zero is an
/// exact no-op. See [`warmify_rgb`]. Pixel-local.
pub fn warmify(buf: &mut [u8], amount: f32) {
    if amount == 0.0 {
        return;
    }
    map_linear_rgb(buf, |rgb| warmify_rgb(rgb, amount));
}

/// Exponent of the vignette's superellipse distance. Fitted to Picasa's
/// `Vignette=1,35,1.4,0,00000000` on the 1024x768 test photo: darkening depends
/// on `(|dx|^6 + |dy|^6)^(1/6)`, `dx` and `dy` being the offsets from the frame
/// centre over half the width and half the height, so the contours are close to
/// the frame's own rounded rectangle, not a circle.
const VIGNETTE_POWER: i32 = 6;
/// Default `size` (the distance where the darkening starts), the fitted value
/// for Picasa's 35.
pub const VIGNETTE_DEFAULT_SIZE: f32 = 0.41;

/// Weight `w` in `[0, amount]` with which the pixel at column `x`, row `y` of
/// a `width` by `height` frame is pulled to the vignette colour.
///
/// With `d` the superellipse distance above divided by its corner value, so
/// `d` is 1 at the corners, `t = clamp((d - size) / (1 - size))` and
/// `w = amount * t^2`. Picasa's measured fall-off is flat inside about 0.38 of
/// the corner distance and then follows this quadratic (luma ratio 0.74 corner
/// to centre against 2.26 in the source: the corners reach black).
/// The one function the byte, float and tiled dispatches share, so all three
/// compute the same mask from the position in the whole frame.
pub(crate) fn vignette_weight(
    x: usize,
    y: usize,
    width: usize,
    height: usize,
    amount: f32,
    size: f32,
) -> f32 {
    if size >= 1.0 {
        return 0.0;
    }
    let dx = (x as f32 + 0.5 - 0.5 * width as f32) / (0.5 * width as f32);
    let dy = (y as f32 + 0.5 - 0.5 * height as f32) / (0.5 * height as f32);
    let corner = 2.0f32.powf(1.0 / VIGNETTE_POWER as f32);
    let d = (dx.powi(VIGNETTE_POWER) + dy.powi(VIGNETTE_POWER)).powf(1.0 / VIGNETTE_POWER as f32)
        / corner;
    let t = ((d - size) / (1.0 - size)).clamp(0.0, 1.0);
    amount * t * t
}

/// Vignette: pull the pixels toward `color` with weight [`vignette_weight`],
/// on the encoded channel values (Picasa's fall-off fits there). The centre is
/// untouched. `amount` and `size` are expected in `[0, 1]`; zero `amount` is an
/// exact no-op. Position comes from `band` alone, so any split of an image
/// into row bands gives identical bytes.
pub fn vignette(buf: &mut [u8], width: u32, band: Band, amount: f32, size: f32, color: [u8; 3]) {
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
    for (r, row) in buf.chunks_exact_mut(row_len).enumerate() {
        let y = band.top as usize + r;
        for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let w = vignette_weight(
                x,
                y,
                width as usize,
                band.full_height as usize,
                amount,
                size,
            );
            if w == 0.0 {
                continue;
            }
            for c in 0..3 {
                let p = px[c] as f32;
                px[c] = (p + (color[c] as f32 - p) * w).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

/// Which of Picasa's frame effects a [`FrameLayout`] draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameKind {
    /// Two coloured bands laid over the photo's outer edge.
    Border,
    /// The photo scaled down on a card with a thicker bottom margin, on a
    /// background.
    Polaroid,
    /// The photo scaled down on a plain background with a soft shadow.
    DropShadow,
    /// The photo scaled down inside a matte, inside a frame band.
    MuseumMatte,
    /// Letterbox bars to a 2.35:1 picture.
    Cinemascope,
}

/// The values a [`FrameLayout`] reads. `width` and `inner` are fractions of
/// the longer side (`width` is the bar strength for [`FrameKind::Cinemascope`]),
/// `angle` is the light direction in degrees, `color` and `color2` the two
/// colours of the effect.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameParams {
    /// Main width (border outer band, polaroid card side, shadow margin,
    /// matte width) as a fraction of the longer side; bar strength for
    /// Cinemascope.
    pub width: f32,
    /// Second width (border inner band, polaroid background margin, shadow
    /// offset, museum frame band) as a fraction of the longer side.
    pub inner: f32,
    /// Direction the light comes from, degrees counter-clockwise from the
    /// right (drop shadow only).
    pub angle: f32,
    /// First colour: border outer band, polaroid card, shadow, matte.
    pub color: [u8; 3],
    /// Second colour: border inner band, polaroid background, shadow
    /// background, museum frame.
    pub color2: [u8; 3],
}

/// What one output pixel of a frame is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FrameSample {
    /// The pixel is left as it is.
    Keep,
    /// A flat colour (encoded channels in `[0, 1]`), fully opaque.
    Colour([f32; 3]),
    /// The scaled-down photo: sample the source at this column and row.
    Photo {
        /// Source column.
        x: f32,
        /// Source row.
        y: f32,
    },
}

/// The narrowest scale a frame shrinks the photo to; a wider margin is
/// clipped by the canvas instead.
pub const FRAME_MIN_SCALE: f32 = 0.25;
/// The Cinemascope picture shape, width over height.
pub const CINEMASCOPE_ASPECT: f32 = 2.35;
/// The polaroid card's bottom margin as a multiple of its side margin.
pub const POLAROID_BOTTOM: f32 = 3.5;
/// The most the drop shadow darkens the background.
const SHADOW_OPACITY: f32 = 0.6;

/// The geometry of one frame effect on a `w` by `h` canvas, the same size as
/// the photo. Border and Cinemascope are overlays: they colour pixels near the
/// edge and keep the rest. Polaroid, Drop Shadow and Museum Matte scale the
/// photo down (uniformly, to fit) inside the canvas and draw around it.
/// [`FrameLayout::sample`] is the one function the byte, float and tiled
/// dispatches share, so all three place every pixel identically.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameLayout {
    kind: FrameKind,
    w: usize,
    h: usize,
    params: FrameParams,
    // Border: outer and inner band widths in pixels; Cinemascope: bar rows
    // (first); Museum Matte: frame band width (first).
    band: [f32; 2],
    // The photo's rectangle in whole pixels (left, top, right, bottom) and its
    // scale on each axis.
    photo: [f32; 4],
    scale: [f32; 2],
    // Polaroid card rectangle.
    card: [f32; 4],
    // Drop shadow rectangle and softness.
    shadow: [f32; 4],
    soft: f32,
}

impl FrameLayout {
    /// The layout of `kind` with `params` on a `width` by `height` canvas.
    pub fn new(kind: FrameKind, params: FrameParams, width: usize, height: usize) -> Self {
        let (wf, hf) = (width as f32, height as f32);
        let long = wf.max(hf);
        let mut l = FrameLayout {
            kind,
            w: width,
            h: height,
            params,
            band: [0.0; 2],
            photo: [0.0, 0.0, wf, hf],
            scale: [1.0; 2],
            card: [0.0; 4],
            shadow: [0.0; 4],
            soft: 1.0,
        };
        // Scale to fit `margin_w` by `margin_h` pixels of frame, then centre
        // the whole block `(left, top, right, bottom)` around the photo.
        let place = |l: &mut FrameLayout, mw: f32, mh: f32, around: [f32; 4]| {
            let s = ((wf - mw) / wf)
                .min((hf - mh) / hf)
                .clamp(FRAME_MIN_SCALE, 1.0);
            let (pw, ph) = ((s * wf).round().max(1.0), (s * hf).round().max(1.0));
            let (bw, bh) = (pw + around[0] + around[2], ph + around[1] + around[3]);
            let x0 = ((wf - bw) / 2.0).round() + around[0];
            let y0 = ((hf - bh) / 2.0).round() + around[1];
            l.photo = [x0, y0, x0 + pw, y0 + ph];
            l.scale = [pw / wf, ph / hf];
        };
        match kind {
            FrameKind::Border => {
                l.band = [(params.width * long).round(), (params.inner * long).round()];
            }
            FrameKind::Cinemascope => {
                let full = ((hf - wf / CINEMASCOPE_ASPECT) / 2.0).max(0.0);
                l.band = [(full * params.width).round(), 0.0];
            }
            FrameKind::Polaroid => {
                let side = (params.width * long).round();
                let bottom = (POLAROID_BOTTOM * side).round();
                let margin = (params.inner * long).round();
                place(
                    &mut l,
                    2.0 * margin + 2.0 * side,
                    2.0 * margin + side + bottom,
                    [side, side, side, bottom],
                );
                l.card = [
                    l.photo[0] - side,
                    l.photo[1] - side,
                    l.photo[2] + side,
                    l.photo[3] + bottom,
                ];
            }
            FrameKind::MuseumMatte => {
                let frame = (params.inner * long).round();
                let matte = (params.width * long).round();
                l.band = [frame, 0.0];
                place(
                    &mut l,
                    2.0 * (frame + matte),
                    2.0 * (frame + matte),
                    [0.0; 4],
                );
            }
            FrameKind::DropShadow => {
                let margin = (params.width * long).round();
                let offset = params.inner * long;
                place(&mut l, 2.0 * margin, 2.0 * margin, [0.0; 4]);
                let a = params.angle.to_radians();
                // The shadow falls away from the light.
                let (dx, dy) = (-a.cos() * offset, a.sin() * offset);
                l.shadow = [
                    l.photo[0] + dx,
                    l.photo[1] + dy,
                    l.photo[2] + dx,
                    l.photo[3] + dy,
                ];
                l.soft = offset.max(1.0);
            }
        }
        l
    }

    /// Whether this layout rescales the photo, so it needs the whole frame
    /// and a copy of it, rather than colouring pixels in place.
    pub fn resamples(&self) -> bool {
        matches!(
            self.kind,
            FrameKind::Polaroid | FrameKind::DropShadow | FrameKind::MuseumMatte
        )
    }

    /// The canvas width and height.
    pub fn size(&self) -> (usize, usize) {
        (self.w, self.h)
    }

    /// The photo's rectangle `(left, top, right, bottom)` in whole pixels.
    pub fn photo_rect(&self) -> [f32; 4] {
        self.photo
    }

    /// Side, in source pixels, of the square window that covers the source a
    /// tile of `edge` output pixels reads; zero when the layout does not
    /// resample.
    pub fn window_side(&self, edge: u32) -> u32 {
        if !self.resamples() {
            return 0;
        }
        let s = self.scale[0].min(self.scale[1]).max(f32::MIN_POSITIVE);
        (edge as f32 / s).ceil() as u32 + 3
    }

    /// What the pixel at column `x`, row `y` is.
    pub fn sample(&self, x: usize, y: usize) -> FrameSample {
        let (xf, yf) = (x as f32, y as f32);
        let rgb = |c: [u8; 3]| c.map(|v| f32::from(v) / 255.0);
        let edge_distance = x.min(y).min(self.w - 1 - x).min(self.h - 1 - y) as f32;
        match self.kind {
            FrameKind::Border => {
                if edge_distance < self.band[0] {
                    FrameSample::Colour(rgb(self.params.color))
                } else if edge_distance < self.band[0] + self.band[1] {
                    FrameSample::Colour(rgb(self.params.color2))
                } else {
                    FrameSample::Keep
                }
            }
            FrameKind::Cinemascope => {
                if yf < self.band[0] || yf >= self.h as f32 - self.band[0] {
                    FrameSample::Colour([0.0; 3])
                } else {
                    FrameSample::Keep
                }
            }
            _ => {
                let p = self.photo;
                if xf >= p[0] && xf < p[2] && yf >= p[1] && yf < p[3] {
                    return FrameSample::Photo {
                        x: (xf + 0.5 - p[0]) / self.scale[0] - 0.5,
                        y: (yf + 0.5 - p[1]) / self.scale[1] - 0.5,
                    };
                }
                FrameSample::Colour(match self.kind {
                    FrameKind::Polaroid => {
                        let c = self.card;
                        rgb(if xf >= c[0] && xf < c[2] && yf >= c[1] && yf < c[3] {
                            self.params.color
                        } else {
                            self.params.color2
                        })
                    }
                    FrameKind::MuseumMatte => rgb(if edge_distance < self.band[0] {
                        self.params.color2
                    } else {
                        self.params.color
                    }),
                    _ => {
                        let s = self.shadow;
                        let (cx, cy) = (xf + 0.5, yf + 0.5);
                        let ramp = |v: f32, lo: f32, hi: f32| {
                            smoothstep(lo - self.soft, lo + self.soft, v)
                                * (1.0 - smoothstep(hi - self.soft, hi + self.soft, v))
                        };
                        let a = SHADOW_OPACITY * ramp(cx, s[0], s[2]) * ramp(cy, s[1], s[3]);
                        let (bg, fg) = (rgb(self.params.color2), rgb(self.params.color));
                        [0, 1, 2].map(|c| bg[c] + (fg[c] - bg[c]) * a)
                    }
                })
            }
        }
    }
}

/// Bilinear sample of a `w` by `h` image at column `x`, row `y` (clamped to
/// the image), channels as `fetch` returns them. The one interpolation the
/// byte, float and tiled frame renders share.
pub(crate) fn frame_bilinear(
    fetch: &mut impl FnMut(usize, usize) -> [f32; 4],
    x: f32,
    y: f32,
    w: usize,
    h: usize,
) -> [f32; 4] {
    let x = x.clamp(0.0, (w - 1) as f32);
    let y = y.clamp(0.0, (h - 1) as f32);
    let (x0, y0) = (x.floor() as usize, y.floor() as usize);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let (p00, p10) = (fetch(x0, y0), fetch(x1, y0));
    let (p01, p11) = (fetch(x0, y1), fetch(x1, y1));
    let mut out = [0.0f32; 4];
    for c in 0..4 {
        let top = p00[c] + (p10[c] - p00[c]) * fx;
        let bot = p01[c] + (p11[c] - p01[c]) * fx;
        out[c] = top + (bot - top) * fy;
    }
    out
}

/// Frame effects (Border, Polaroid, Drop Shadow, Museum Matte, Cinemascope)
/// in place, dimensions unchanged. `layout` was built for this `width` and
/// `band.full_height`. A layout that only colours pixels near the edge
/// (Border, Cinemascope) works on any row band; one that rescales the photo
/// needs the whole frame (`band` covering all rows) and is skipped otherwise.
/// Bilinear interpolation runs on the encoded bytes.
pub fn frame(buf: &mut [u8], width: u32, band: Band, layout: &FrameLayout) {
    let w = width as usize;
    let row_len = w * 4;
    if w == 0 || buf.is_empty() || !buf.len().is_multiple_of(row_len) {
        return;
    }
    let rows = buf.len() / row_len;
    if layout.size() != (w, band.full_height as usize)
        || band.top as usize + rows > band.full_height as usize
    {
        return;
    }
    let colour = |px: &mut [u8], c: [f32; 3]| {
        for k in 0..3 {
            px[k] = (c[k] * 255.0).round().clamp(0.0, 255.0) as u8;
        }
        px[3] = 255;
    };
    if layout.resamples() {
        if band.top != 0 || rows != band.full_height as usize {
            return;
        }
        let src = buf.to_vec();
        let h = rows;
        for (i, px) in buf.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            match layout.sample(i % w, i / w) {
                FrameSample::Keep => {}
                FrameSample::Colour(c) => colour(px, c),
                FrameSample::Photo { x, y } => {
                    let mut fetch = |xx: usize, yy: usize| {
                        let o = (yy * w + xx) * 4;
                        [
                            f32::from(src[o]) / 255.0,
                            f32::from(src[o + 1]) / 255.0,
                            f32::from(src[o + 2]) / 255.0,
                            f32::from(src[o + 3]) / 255.0,
                        ]
                    };
                    let v = frame_bilinear(&mut fetch, x, y, w, h);
                    for k in 0..4 {
                        px[k] = (v[k] * 255.0).round().clamp(0.0, 255.0) as u8;
                    }
                }
            }
        }
        return;
    }
    for (r, row) in buf.chunks_exact_mut(row_len).enumerate() {
        let y = band.top as usize + r;
        for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            if let FrameSample::Colour(c) = layout.sample(x, y) {
                colour(px, c);
            }
        }
    }
}

/// Invert Colors: every colour channel `v` moves toward `255 - v` by `amount`
/// (`[0, 1]`, on the encoded value), alpha is kept. At `amount == 1`, the
/// tile's value, the result is exactly `255 - v`, so inverting twice is the
/// identity; zero is an exact no-op. Pixel-local.
pub fn invert(buf: &mut [u8], amount: f32) {
    if amount == 0.0 {
        return;
    }
    for px in buf.as_chunks_mut::<4>().0 {
        for v in px.iter_mut().take(3) {
            *v = if amount == 1.0 {
                255 - *v
            } else {
                let p = f32::from(*v);
                (p + (255.0 - 2.0 * p) * amount).round().clamp(0.0, 255.0) as u8
            };
        }
    }
}

/// Invert on a linear channel, the float kernel's body: the encoded value `e`
/// moves toward `1 - e` by `amount`, `decode(e + (1 - 2e) * amount)`.
pub(crate) fn invert_rgb(rgb: [f32; 3], amount: f32) -> [f32; 3] {
    rgb.map(|v| {
        let e = encode_unit(v.clamp(0.0, 1.0));
        decode_unit(e + (1.0 - 2.0 * e) * amount)
    })
}

/// Posterize one linear pixel to `levels` evenly spaced encoded values per
/// channel: `round(e * (levels - 1)) / (levels - 1)` on the encoded value `e`.
/// Always at most `levels` distinct output values per channel. `levels` is
/// expected in `[2, 255]`; a smaller value is treated as 2. Callers skip zero,
/// the identity.
pub(crate) fn posterize_rgb(rgb: [f32; 3], levels: u8) -> [f32; 3] {
    let steps = f32::from(levels.max(2) - 1);
    rgb.map(|v| {
        let e = encode_unit(v.clamp(0.0, 1.0));
        decode_unit((e * steps).round() / steps)
    })
}

/// Posterize (Picasa's `QuantizePalette`): see [`posterize_rgb`]. Pixel-local.
pub fn posterize(buf: &mut [u8], levels: u8) {
    if levels == 0 {
        return;
    }
    map_linear_rgb(buf, |rgb| posterize_rgb(rgb, levels));
}

/// The side in pixels of a pixelate block: `fraction` of the longer side,
/// rounded, at least 1. A side of 1 leaves the image as it is.
pub fn pixelate_block(fraction: f32, width: u32, height: u32) -> u32 {
    let side = f64::from(fraction) * f64::from(width.max(height));
    (side.round() as u32).max(1)
}

/// Pixelate: replace every `block` by `block` cell, the grid anchored at the
/// top-left of the whole frame (cells on the right and bottom edges are
/// clipped), with its mean in linear light. The sum runs row by row over the
/// cell in `f64`, the order the float and tiled kernels use. A neighbourhood
/// op: it reads the whole cell, so it is a whole-buffer pass, never banded.
/// `fraction` zero, or a block of one pixel, is an exact no-op.
pub fn pixelate(buf: &mut [u8], width: u32, height: u32, fraction: f32) {
    let block = pixelate_block(fraction, width, height) as usize;
    let (w, h) = (width as usize, height as usize);
    if fraction == 0.0 || block <= 1 || w == 0 || h == 0 || buf.len() != w * h * 4 {
        return;
    }
    for by in (0..h).step_by(block) {
        let y1 = (by + block).min(h);
        for bx in (0..w).step_by(block) {
            let x1 = (bx + block).min(w);
            let mut sum = [0.0f64; 3];
            for y in by..y1 {
                for x in bx..x1 {
                    let i = (y * w + x) * 4;
                    for c in 0..3 {
                        sum[c] += f64::from(srgb_to_linear(buf[i + c]));
                    }
                }
            }
            let n = ((y1 - by) * (x1 - bx)) as f64;
            let out = sum.map(|s| linear_to_srgb((s / n) as f32));
            for y in by..y1 {
                for x in bx..x1 {
                    let i = (y * w + x) * 4;
                    buf[i..i + 3].copy_from_slice(&out);
                }
            }
        }
    }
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

/// Luma weights of Picasa's `PicnikTint` (doubles at 0xcf4060, 0xcf4068 and
/// 0xcf4058 of Picasa3.exe, read by the per-level table builder at 0xbce2f0):
/// 0.3086 R + 0.6094 G + 0.082 B, applied to sRGB-encoded 0..255 values.
const TINT_LUMA: [f64; 3] = [0.3086, 0.6094, 0.082];

/// Bias added to the pixel luma before it is cut to a level. Measured on 3072
/// flat saturated patches exported through Picasa: the level is `floor(y)` for
/// a fraction below 0.5 and `floor(y) + 1` for one above about 0.9, with a
/// smooth mix between (the stage that makes the level was not read from the
/// binary); `floor(y + 0.3)` matches 82 percent of patches and the mean.
const TINT_LEVEL_BIAS: f64 = 0.3;

/// Picasa's tint table: one encoded colour (each channel `0..=1`, already a
/// whole 8-bit level over 255) per grey level `0..=255`.
pub(crate) type TintLut = Vec<[f32; 3]>;

/// Builds the table of [`tint_parity_rgb`] for a picked sRGB colour, once per
/// call. This is Picasa's table builder (0xbce2f0), level by level: the colour's
/// luma `yc` is rounded to a whole level, level `i` gives `C + (i - yc)` on
/// every channel, and a channel pushed outside `0..=255` is clamped with the
/// luma it lost handed back to the channels still free (divided by their weight
/// sum, so luma is kept). The result is cut to a whole level by the binary's
/// truncating conversion: down, or up when the level overflowed 255 (the binary
/// works on `255 - v` then, which is what the exports show).
pub(crate) fn tint_parity_offsets(color: [u8; 3]) -> TintLut {
    let c = color.map(f64::from);
    let yc = (c[0] * TINT_LUMA[0] + c[1] * TINT_LUMA[1] + c[2] * TINT_LUMA[2] + 0.5)
        .floor()
        .clamp(0.0, 255.0);
    (0..256)
        .map(|i| {
            let d = f64::from(i) - yc;
            let mut v = [c[0] + d, c[1] + d, c[2] + d];
            // Picasa works on 255 - v when a channel overflows, and truncates
            // there, so an overflowing level rounds up and any other rounds down.
            let overflow = v.iter().any(|&x| x > 255.0);
            for _ in 0..8 {
                let mut lost = 0.0;
                for k in 0..3 {
                    let clamped = v[k].clamp(0.0, 255.0);
                    lost += (v[k] - clamped) * TINT_LUMA[k];
                    v[k] = clamped;
                }
                if lost.abs() < 1.0e-9 {
                    break;
                }
                let mut den = 0.0;
                let mut free = [false; 3];
                for k in 0..3 {
                    free[k] = if lost > 0.0 { v[k] < 255.0 } else { v[k] > 0.0 };
                    if free[k] {
                        den += TINT_LUMA[k];
                    }
                }
                if den <= 0.0 {
                    break;
                }
                for k in 0..3 {
                    if free[k] {
                        v[k] += lost / den;
                    }
                }
            }
            v.map(|x| {
                let x = x.clamp(0.0, 255.0);
                let level = if overflow { x.ceil() } else { x.floor() };
                (level / 255.0) as f32
            })
        })
        .collect()
}

/// Tint with Picasa parity: the one parity function, shared by the byte
/// ([`tint_with`]) and float (`float::effects::tint_parity`) dispatches.
///
/// `PicnikTint` is a table lookup on the pixel's encoded luma. The stored colour
/// is `AARRGGBB` (the alpha byte has no effect). The level is the luma
/// `0.3086 R + 0.6094 G + 0.082 B` of the sRGB-encoded pixel, cut to a whole
/// level; the output is `lut[level]` ([`tint_parity_offsets`]), so the pixel's
/// own chroma is discarded and a grey colour is the identity on grey. `amount`
/// blends the result with the original in linear light. [`tint_rgb`] stays the
/// kernel for render versions 1 to 3.
pub(crate) fn tint_parity_rgb(rgb: [f32; 3], lut: &TintLut, amount: f32) -> [f32; 3] {
    let enc = rgb.map(|c| f64::from(encode_unit(c.clamp(0.0, 1.0))) * 255.0);
    let y = TINT_LUMA[0] * enc[0] + TINT_LUMA[1] * enc[1] + TINT_LUMA[2] * enc[2];
    let level = ((y + TINT_LEVEL_BIAS).floor().clamp(0.0, 255.0)) as usize;
    let out = lut[level].map(decode_unit);
    lerp3(rgb, out, amount)
}

pub(crate) fn encode_unit(v: f32) -> f32 {
    if v <= 0.003_130_8 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

pub(crate) fn decode_unit(e: f32) -> f32 {
    if e <= 0.040_45 {
        e / 12.92
    } else {
        ((e + 0.055) / 1.055).powf(2.4)
    }
}

/// [`tint`], or with `parity` the Picasa-parity kernel (render version 4).
pub fn tint_with(buf: &mut [u8], color: [u8; 3], amount: f32, parity: bool) {
    if !parity {
        return tint(buf, color, amount);
    }
    if amount == 0.0 {
        return;
    }
    let lut = tint_parity_offsets(color);
    map_linear_rgb(buf, |rgb| tint_parity_rgb(rgb, &lut, amount));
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

/// Box radius, in half-resolution pixels, of the Picasa-parity soft focus
/// (render versions 4 and 5): `max(1, round(6 * max(W, H) / 1024))`. Six at a
/// 1024 px long side was fitted to Picasa 3.9 on test1; that the radius scales
/// with the long side is assumed (only 1024x768 was measured).
pub(crate) fn soft_focus_parity_radius(width: u32, height: u32) -> usize {
    ((6.0 * width.max(height) as f64 / 1024.0).round() as usize).max(1)
}

/// The Picasa-parity soft focus mask at pixel `(x, y)` of a `width` by
/// `height` image: `amount * smoothstep(size, size + delta, d)` with the
/// pixel centre's distance from `centre` measured in units of HALF THE IMAGE
/// DIAGONAL (versions 1 to 3 use half the long side) and v1's
/// `delta = max(0.60 * (1 - sharpness), 0.02)`, clamped to `[0, 1]`. Picasa's
/// default record `radblur=1,0.5,0.5,0,0` is amount 1, size 0, sharpness 0:
/// its blend rises as a smoothstep from the centre to 383 px on 1024x768
/// (0.598 of the half-diagonal). On 4:3 photos the half-diagonal and 1.67
/// times half the short side are the same length, so which one Picasa uses is
/// not settled by the measurements. One function for the byte, float and
/// tiled kernels so they agree to the bit.
#[allow(clippy::too_many_arguments)]
pub(crate) fn soft_focus_parity_mask(
    x: usize,
    y: usize,
    width: u32,
    height: u32,
    amount: f32,
    size: f32,
    sharpness: f32,
    centre: [f32; 2],
) -> f32 {
    let (cx, cy) = (centre[0] * width as f32, centre[1] * height as f32);
    let half_diag = 0.5 * (width as f32).hypot(height as f32);
    let d = (x as f32 + 0.5 - cx).hypot(y as f32 + 0.5 - cy) / half_diag;
    let delta = (0.60 * (1.0 - sharpness)).max(0.02);
    let m = amount * smoothstep(size, size + delta, d);
    if m.is_nan() {
        0.0
    } else {
        m.clamp(0.0, 1.0)
    }
}

/// The blend of the Picasa-parity soft focus on one 8-bit sRGB code:
/// `s + floor(m * (b - s))`. The floor is Picasa's: a sharp pixel under any
/// mask above zero loses up to one level (a 200 checker square at the centre
/// reads 199), and flat areas, where `b == s`, never change.
pub(crate) fn soft_focus_parity_code(sharp: u8, blurred: u8, m: f32) -> u8 {
    let step = (m * (blurred as f32 - sharp as f32)).floor();
    (sharp as f32 + step).clamp(0.0, 255.0) as u8
}

/// The 8-bit code a linear-light channel encodes to, exactly as
/// `LinearImage::to_srgb8` does (clamp, sRGB OETF, round).
pub(crate) fn parity_code_of(c: f32) -> u8 {
    (encode_unit(c.clamp(0.0, 1.0)) * 255.0)
        .round()
        .clamp(0.0, 255.0) as u8
}

/// The blurred copy of the Picasa-parity soft focus, built from the 8-bit sRGB
/// codes of the whole image (render versions 4 and 5). Picasa blurs encoded
/// values with integer arithmetic at half resolution:
///
/// 1. each 2x2 block is averaged, `floor(sum / 4)` (an odd last row or column
///    is repeated);
/// 2. two rounds of a horizontal then a vertical box of width `2r + 1`
///    ([`soft_focus_parity_radius`]), each pass `floor(sum / (2r + 1))`, the
///    edges clamped;
/// 3. each half-resolution pixel covers its 2x2 block again (nearest).
///
/// The five floors darken detail by about two levels while flat areas stay
/// exact: Picasa turns a 0/200 checker into 98.04 (this blur 98.01) and test1
/// by -2.03 (this kernel -2.08, -2.07, -2.02 in the model, logs-1p0-closeout-2026-11-16/F/
/// FIT.md). Feed every pixel once through [`Self::add`], then call
/// [`Self::finish`].
pub(crate) struct SoftFocusParityBlur {
    width: usize,
    height: usize,
    half_w: usize,
    half_h: usize,
    radius: usize,
    sums: Vec<[u16; 3]>,
    blurred: Vec<[u8; 3]>,
}

impl SoftFocusParityBlur {
    /// Bytes the blur holds at its peak for a `width` by `height` image: the
    /// 2x2 sums (6 bytes) plus two half-resolution code planes (3 bytes each)
    /// per half-resolution pixel.
    pub(crate) fn bytes(width: u32, height: u32) -> u64 {
        let half = u64::from(width.div_ceil(2)) * u64::from(height.div_ceil(2));
        half * 12
    }

    pub(crate) fn new(width: u32, height: u32) -> Self {
        let (half_w, half_h) = (width.div_ceil(2) as usize, height.div_ceil(2) as usize);
        Self {
            width: width as usize,
            height: height as usize,
            half_w,
            half_h,
            radius: soft_focus_parity_radius(width, height),
            sums: vec![[0; 3]; half_w * half_h],
            blurred: Vec::new(),
        }
    }

    /// Add the codes of pixel `(x, y)`. A pixel on an odd last row or column
    /// counts for the repeated row or column too.
    pub(crate) fn add(&mut self, x: usize, y: usize, rgb: [u8; 3]) {
        let wx = if self.width % 2 == 1 && x + 1 == self.width {
            2
        } else {
            1
        };
        let wy = if self.height % 2 == 1 && y + 1 == self.height {
            2
        } else {
            1
        };
        let cell = &mut self.sums[(y / 2) * self.half_w + x / 2];
        for c in 0..3 {
            cell[c] += rgb[c] as u16 * wx * wy;
        }
    }

    /// Average the 2x2 blocks and run the two rounds of box passes.
    pub(crate) fn finish(&mut self) {
        let mut plane: Vec<[u8; 3]> = self
            .sums
            .iter()
            .map(|s| [(s[0] / 4) as u8, (s[1] / 4) as u8, (s[2] / 4) as u8])
            .collect();
        self.sums = Vec::new();
        let mut scratch = vec![[0u8; 3]; plane.len()];
        let (hw, hh, r) = (self.half_w, self.half_h, self.radius);
        for _ in 0..2 {
            int_box_pass(&plane, &mut scratch, hh, hw, hw, 1, r);
            int_box_pass(&scratch, &mut plane, hw, hh, 1, hw, r);
        }
        self.blurred = plane;
    }

    /// The blurred codes at full-resolution pixel `(x, y)`.
    pub(crate) fn at(&self, x: usize, y: usize) -> [u8; 3] {
        self.blurred[(y / 2) * self.half_w + x / 2]
    }
}

/// One integer box pass of width `2r + 1` along `lines` lines of `len` codes
/// (line `n` starts at `n * line_stride`, pixels `step` apart), edges clamped,
/// `floor(sum / (2r + 1))`.
fn int_box_pass(
    src: &[[u8; 3]],
    dst: &mut [[u8; 3]],
    lines: usize,
    len: usize,
    line_stride: usize,
    step: usize,
    r: usize,
) {
    let window = (2 * r + 1) as u32;
    let last = len as isize - 1;
    let r = r as isize;
    for line in 0..lines {
        let start = line * line_stride;
        let at = |i: isize| src[start + i.clamp(0, last) as usize * step];
        let mut sum = [0u32; 3];
        for i in -r..=r {
            let p = at(i);
            for c in 0..3 {
                sum[c] += p[c] as u32;
            }
        }
        for i in 0..len as isize {
            let out = &mut dst[start + i as usize * step];
            for c in 0..3 {
                out[c] = (sum[c] / window) as u8;
            }
            let (add, sub) = (at(i + r + 1), at(i - r));
            for c in 0..3 {
                sum[c] = sum[c] + add[c] as u32 - sub[c] as u32;
            }
        }
    }
}

/// [`soft_focus`], or with `parity` the Picasa-parity kernel (render versions
/// 4 and 5): the integer half-resolution blur of [`SoftFocusParityBlur`] on
/// the 8-bit sRGB codes, blended with [`soft_focus_parity_code`] under
/// [`soft_focus_parity_mask`]. Pixels with a zero mask keep their bytes; alpha
/// is never changed. Zero `amount`, a zero dimension or a buffer that is not
/// `width * height * 4` bytes is an exact no-op. Needs the whole image.
#[allow(clippy::too_many_arguments)]
pub fn soft_focus_with(
    buf: &mut [u8],
    width: u32,
    height: u32,
    amount: f32,
    size: f32,
    sharpness: f32,
    centre: [f32; 2],
    parity: bool,
) {
    if !parity {
        return soft_focus(buf, width, height, amount, size, sharpness, centre);
    }
    if amount == 0.0 || !valid_rgba(buf, width, height) {
        return;
    }
    let w = width as usize;
    let mut blur = SoftFocusParityBlur::new(width, height);
    for (i, px) in buf.as_chunks::<4>().0.iter().enumerate() {
        blur.add(i % w, i / w, [px[0], px[1], px[2]]);
    }
    blur.finish();
    for (i, px) in buf.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = (i % w, i / w);
        let m = soft_focus_parity_mask(x, y, width, height, amount, size, sharpness, centre);
        if m == 0.0 {
            continue;
        }
        let b = blur.at(x, y);
        for c in 0..3 {
            px[c] = soft_focus_parity_code(px[c], b[c], m);
        }
    }
}

/// [`soft_focus_parity_code`] on one linear-light pixel of the float pipeline:
/// the pixel's codes (as `LinearImage::to_srgb8` would write them) are
/// blended with the blurred codes `b`, and a channel whose code changes takes
/// the decode-table value, so the float render writes the same bytes as the
/// byte kernel. A channel whose code does not change keeps its float value.
pub(crate) fn soft_focus_parity_linear(p: &mut [f32; 4], b: [u8; 3], m: f32) {
    if m == 0.0 {
        return;
    }
    let table = crate::linear::decode_table();
    for (c, v) in p.iter_mut().take(3).enumerate() {
        let code = parity_code_of(*v);
        let out = soft_focus_parity_code(code, b[c], m);
        if out != code {
            *v = table[out as usize];
        }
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
    // Compared as a pixel count: `w * h * 4` overflows u64 at `u32::MAX` sides.
    if !rgba.len().is_multiple_of(4)
        || wl * hl != (rgba.len() / 4) as u64
        || wl * hl <= ANALYSIS_SAMPLE_PIXELS
    {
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

/// How many source pixels each pixel of [`analysis_sample`] stands for:
/// `w * h / (sample width * sample height)`, `1.0` for a photo that is not
/// subsampled. [`auto_color_sampled`] multiplies its histogram counts by it so
/// that Picasa's 32-bit overflow on very large cells happens where it does at
/// full resolution. `rgba_len` is the byte length of the buffer that was
/// sampled: a buffer that does not match the dimensions is not subsampled by
/// [`analysis_sample`], so its scale is `1.0` too.
pub fn analysis_scale(w: u32, h: u32, rgba_len: usize) -> f64 {
    let (wl, hl) = (u64::from(w), u64::from(h));
    if !rgba_len.is_multiple_of(4)
        || wl * hl != (rgba_len / 4) as u64
        || wl * hl <= ANALYSIS_SAMPLE_PIXELS
    {
        return 1.0;
    }
    let k = ((wl * hl) as f64 / ANALYSIS_SAMPLE_PIXELS as f64)
        .sqrt()
        .ceil()
        .max(1.0) as u64;
    (wl * hl) as f64 / (wl.div_ceil(k) * hl.div_ceil(k)) as f64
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

/// Picasa 3's cone-to-RGB matrix, rows `(l, m, s)` to `(r, g, b)`: the nine
/// floats at Picasa3.exe `0xcf47b0..=0xcf47d0` (stored last element first),
/// read by the colour stage at `0x90eda0`. Its inverse is the RGB-to-cone
/// matrix (the stage inverts it in place with `0xa4a140`).
const PICASA_CONE_TO_RGB: [[f32; 3]; 3] = [
    [1.9044, 0.4508, -0.3826],
    [-0.0532, 1.8018, 0.1995],
    [0.0491, -0.3057, 1.8576],
];

/// Inverse of [`PICASA_CONE_TO_RGB`] the way Picasa computes it (`0xa4a0a0`,
/// `0xa4a140`): float adjugate over a float determinant, intermediates at
/// double precision (the 32-bit Windows x87 default), every stored value a
/// float.
fn picasa_rgb_to_cone() -> [[f32; 3]; 3] {
    let m: Vec<f64> = PICASA_CONE_TO_RGB
        .iter()
        .flatten()
        .map(|&v| f64::from(v))
        .collect();
    let adj = [
        m[8] * m[4] - m[7] * m[5],
        m[7] * m[2] - m[1] * m[8],
        m[5] * m[1] - m[4] * m[2],
        m[5] * m[6] - m[3] * m[8],
        m[8] * m[0] - m[6] * m[2],
        m[3] * m[2] - m[5] * m[0],
        m[7] * m[3] - m[6] * m[4],
        m[1] * m[6] - m[7] * m[0],
        m[4] * m[0] - m[3] * m[1],
    ];
    let det = (m[0] * m[4] * m[8] - m[5] * m[0] * m[7] - m[3] * m[1] * m[8]
        + m[5] * m[1] * m[6]
        + m[2] * m[3] * m[7]
        - m[2] * m[4] * m[6]) as f32;
    let r = (1.0 / f64::from(det)) as f32;
    let at = |i: usize| (f64::from(adj[i] as f32) * f64::from(r)) as f32;
    [
        [at(0), at(1), at(2)],
        [at(3), at(4), at(5)],
        [at(6), at(7), at(8)],
    ]
}

/// Picasa's colour matrix for cone gains `g` (the stored [`NeutralBalance`] of
/// a version 4 or 5 render): `F = M diag(g) A` with `A` the RGB-to-cone matrix
/// and `M` the cone-to-RGB matrix, rounded to float as Picasa stores it
/// (`0x90eda0`). Gains of exactly 1 give the identity up to float rounding.
pub(crate) fn picasa_balance_matrix(balance: NeutralBalance) -> [[f32; 3]; 3] {
    let a = picasa_rgb_to_cone();
    let g = [balance.l, balance.m, balance.s].map(f64::from);
    let mut f = [[0.0f32; 3]; 3];
    for (i, row) in f.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            let mut acc = 0.0f64;
            for (k, gk) in g.iter().enumerate() {
                acc += f64::from(PICASA_CONE_TO_RGB[i][k]) * (gk * f64::from(a[k][j]));
            }
            *v = acc as f32;
        }
    }
    f
}

/// Cone gains that take Picasa's white estimate `white` (`r, g, b` as bytes)
/// to the grey of the same luma, `g_i = (A grey)_i / (A white)_i` with
/// `grey = (r * 77 + g * 151 + b * 28) >> 8` (`0x90eda0`, zero channels read as
/// 1). Each gain is a float, as Picasa stores it.
fn picasa_cone_gains(white: [u32; 3]) -> NeutralBalance {
    let [r, g, b] = white.map(|v| v.max(1));
    let luma = (g * 0x97 + r * 0x4d + b * 0x1c) >> 8;
    let a = picasa_rgb_to_cone();
    let dot = |row: [f32; 3], c: [u32; 3]| {
        (0..3)
            .map(|k| f64::from(row[k]) * f64::from(c[k]))
            .sum::<f64>() as f32
    };
    let gain = |i: usize| {
        let grey = dot(a[i], [luma; 3]);
        let white = dot(a[i], [r, g, b]);
        (f64::from(grey) / f64::from(white)) as f32
    };
    NeutralBalance {
        l: gain(0),
        m: gain(1),
        s: gain(2),
    }
}

/// Picasa's white estimate of a photo (`0x90f8f0`): a weighted centroid of the
/// colour-ratio histogram of its neutral-ish pixels, as `[r, 128, b]` bytes.
///
/// A pixel counts when its green is 32 to 224 and every channel is within a
/// factor of two of green (strict). Its coordinates are
/// `a = trunc((r - g) * 32 / min(r, g)) + 32` and the same for blue, clamped
/// to `0..=63`; the 64 x 64 histogram cell `(b, a)` is incremented. Cell
/// `(i, j)` is then weighted: with `w = (32 - max(|i - 32|, |j - 32|))^3 >> 5`
/// the cell becomes `(count * w) >> 8`, and is dropped when `w < 1`. The
/// centroid of the weighted cells, truncated toward zero to a whole cell and clamped to `-32..=32`,
/// becomes a byte ratio: `(c + 32) * 4` for `c >= 0` and `4096 / (32 - c)` below,
/// that is `128 * r / g`. Green is fixed at `0x80`. `None` when no pixel counts.
/// Pixels with alpha 0 are skipped (Picasa has no alpha).
///
/// Picasa runs this over the full photo with 32-bit integers: `count * w` wraps
/// for a cell holding more than `2^32 / w` pixels (over four million at the
/// centre), which drops that cell from the centroid. `scale` multiplies the
/// counts of an [`analysis_sample`] back to full-resolution size so the wrap
/// falls where it does in Picasa (`1.0` for pixels that are not a sample).
fn picasa_white_estimate(rgba: &[u8], scale: f64) -> Option<[u32; 3]> {
    let mut hist = [[0u64; 64]; 64];
    let mut n = 0u64;
    for px in rgba.as_chunks::<4>().0 {
        if px[3] == 0 {
            continue;
        }
        let (r, g, b) = (i32::from(px[0]), i32::from(px[1]), i32::from(px[2]));
        if !(0x20..=0xe0).contains(&g) || g >= 2 * r || r >= 2 * g || g >= 2 * b || b >= 2 * g {
            continue;
        }
        let a = ((r - g) * 32 / r.min(g) + 32).clamp(0, 63) as usize;
        let bb = ((b - g) * 32 / b.min(g) + 32).clamp(0, 63) as usize;
        hist[bb][a] += 1;
        n += 1;
    }
    if n == 0 {
        return None;
    }
    let (mut total, mut sum_a, mut sum_b) = (0i32, 0i32, 0i32);
    for (i, row) in hist.iter().enumerate() {
        for (j, &count) in row.iter().enumerate() {
            let d = (i as i32 - 32).abs().max((j as i32 - 32).abs());
            let weight = (32 - d).pow(3) >> 5;
            if weight < 1 || count == 0 {
                continue;
            }
            // Picasa's unsigned 32-bit product at full resolution (`scale` source
            // pixels per counted pixel), then a floor shift; the sums are int32.
            let full = (count as f64 * scale).round() as u64;
            let cell = (((full * weight as u64) & 0xffff_ffff) >> 8) as i32;
            total = total.wrapping_add(cell);
            sum_a = sum_a.wrapping_add((j as i32 - 32).wrapping_mul(cell));
            sum_b = sum_b.wrapping_add((i as i32 - 32).wrapping_mul(cell));
        }
    }
    if total == 0 {
        return None;
    }
    let ratio = |sum: i32| -> u32 {
        // Truncating division, as Picasa's `idiv`.
        let c = sum.wrapping_div(total).clamp(-32, 32);
        let v = if c < 0 { 4096 / (32 - c) } else { (c + 32) * 4 };
        v.clamp(0, 255) as u32
    };
    Some([ratio(sum_a), 0x80, ratio(sum_b)])
}

/// Picasa 3's Auto Color, re-derived from Picasa3.exe (the `autocolor` filter
/// table entry at `0xcd06c8`: wrapper `0x8f82a0`, estimate `0x90f8f0`, apply
/// `0x90eda0`), as a stored [`NeutralBalance`].
///
/// [`picasa_white_estimate`] finds the photo's white as a bounded
/// colour-ratio centroid over its neutral-ish pixels; the gains are the cone
/// gains that take that white to the grey of equal luma
/// ([`picasa_cone_gains`]). Render versions 4 and 5 apply them as Picasa does,
/// `M diag(g) A` on the sRGB-encoded channels (`neutral_balance_with`).
/// There is no strength factor and no dead band: Picasa corrects a 3 % cast
/// as it corrects a 30 % one, and the white ratio is clamped to 0.5..2. The
/// white is a whole-buffer statistic, so a small [`analysis_sample`] gives it
/// to within one cell of the full photo. `None` when no pixel counts or the
/// estimate is exactly neutral (`128, 128, 128`), where Picasa's own matrix is
/// the identity.
pub fn auto_color(rgba: &[u8]) -> Option<NeutralBalance> {
    auto_color_with(rgba, true)
}

/// [`auto_color`] for the kernel the stack renders with: with `parity` (render
/// versions 4 and 5) the cone gains of Picasa's white estimate; otherwise the
/// full Bradford gains that neutralise that same white
/// ([`neutral_balance_from_sample`]), which is what versions 1 to 3 can render.
/// Picasa's own matrix is the identity at a neutral white up to one level of
/// truncation (its R and B diagonals are 65535/65536); `None` there is a
/// deliberate deviation of at most one level.
pub fn auto_color_with(rgba: &[u8], parity: bool) -> Option<NeutralBalance> {
    auto_color_sampled(rgba, parity, 1.0)
}

/// [`auto_color_with`] for pixels that are an [`analysis_sample`] of a larger
/// photo, with `scale` from [`analysis_scale`]. Picasa builds its histogram
/// over the full photo and multiplies each count by a weight as a 32-bit
/// unsigned integer, so a photo whose central cell holds over four million
/// pixels overflows and loses that cell; the scaled counts reproduce that.
pub fn auto_color_sampled(rgba: &[u8], parity: bool, scale: f64) -> Option<NeutralBalance> {
    let white = picasa_white_estimate(rgba, scale.max(1.0))?;
    if white == [0x80; 3] {
        return None;
    }
    Some(if parity {
        picasa_cone_gains(white)
    } else {
        neutral_balance_from_sample(white.map(|v| v as u8))
    })
}

/// The three constants of the render version 6 white refinement
/// ([`auto_color_refined`]). Fixed for the product: [`REFINE_V6`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RefineParams {
    /// Chroma radius: a pixel supports the white when its `(r/g, b/g)` lies
    /// within this Euclidean distance of the white's `(r/g, b/g)`.
    pub radius: f64,
    /// Minimum support: the supporting pixels as a fraction of the opaque
    /// pixels. Below it the refinement is skipped and the result is Picasa's.
    pub min_support: f64,
    /// Cap on the fixed-point iterations.
    pub max_iter: u32,
}

/// The render version 6 refinement constants, frozen (constants v2). Radius
/// 0.03, cap 24 and Picasa's quantised start white; the minimum support was
/// chosen by docs/auto-color-gate-n/V6-CONSTANTS-v2-SELECTION.md over
/// {0.40, 0.30, 0.20, 0.15, 0.10, 0.05}: among the cells that pass test1 blue,
/// rgbgrey exact and N1b on all 16 region photos in both sampled and full
/// analysis, the one with the most Q5 passes on q01..q05, ties to the higher
/// support. Only 0.40 passes N1b 16 of 16 (it gives Q5 3 of 5; in-sample, all 5
/// eligible photos seen, selected after held-out exposure, held-out 0). Third
/// iteration: 0.50, moved up from 0.40 after the pale-band negative b04 (start
/// support 0.492); it gives Q5 2 of 5 and still passes N1b 16 of 16.
/// Never change these: a different value is a different render version.
pub const REFINE_V6: RefineParams = RefineParams {
    radius: 0.03,
    min_support: 0.50,
    max_iter: 24,
};

/// [`picasa_cone_gains`] for a white at full precision (`r, g, b` as floats,
/// any positive scale): `grey = (r * 77 + g * 151 + b * 28) / 256` without the
/// byte truncation.
fn picasa_cone_gains_f(white: [f64; 3]) -> NeutralBalance {
    let a = picasa_rgb_to_cone();
    let luma = (white[0] * 77.0 + white[1] * 151.0 + white[2] * 28.0) / 256.0;
    let dot = |row: [f32; 3], c: [f64; 3]| (0..3).map(|k| f64::from(row[k]) * c[k]).sum::<f64>();
    let gain = |i: usize| (dot(a[i], [luma; 3]) / dot(a[i], white)) as f32;
    NeutralBalance {
        l: gain(0),
        m: gain(1),
        s: gain(2),
    }
}

/// What [`refine_white`] did, for diagnostics and for the gains.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RefineTrace {
    /// Picasa's white as `(r/g, b/g)`.
    pub start: [f64; 2],
    /// The refined white as `(r/g, b/g)`; equal to `start` when skipped.
    pub white: [f64; 2],
    /// Supporting pixels at `start`, as a fraction of the opaque pixels.
    pub support_start: f64,
    /// Supporting pixels at the last accepted white, as that fraction.
    pub support_end: f64,
    /// Iterations that moved the white.
    pub iterations: u32,
    /// Whether the refinement ran. When false the result is Picasa's.
    pub refined: bool,
}

/// Refine Picasa's white at full precision, pixel by pixel. `start` is the
/// white as `(r/g, b/g)`. Every opaque pixel that passes Picasa's neutral-ish
/// gate (green 32 to 224, every channel within a factor of two of green)
/// and lies within `radius` of the current white in `(r/g, b/g)` supports it;
/// the next white is the mean `(r/g, b/g)` of the supporting pixels. This
/// repeats to a fixed point (change under `1e-6`) or `max_iter` steps. It is
/// skipped (`refined` false) when the support at `start` is under
/// `min_support` of the opaque pixels. If the support falls under it on a
/// later step, the last white that met it stands. It uses no tiles, no
/// connectivity and no per-photo parameter.
fn refine_white(rgba: &[u8], start: [f64; 2], p: &RefineParams) -> RefineTrace {
    let mut chroma: Vec<[f32; 2]> = Vec::new();
    let mut opaque = 0u64;
    for px in rgba.as_chunks::<4>().0 {
        if px[3] == 0 {
            continue;
        }
        opaque += 1;
        let (r, g, b) = (i32::from(px[0]), i32::from(px[1]), i32::from(px[2]));
        if !(0x20..=0xe0).contains(&g) || g >= 2 * r || r >= 2 * g || g >= 2 * b || b >= 2 * g {
            continue;
        }
        chroma.push([r as f32 / g as f32, b as f32 / g as f32]);
    }
    let need = (p.min_support * opaque as f64).ceil().max(1.0) as u64;
    let frac = |n: u64| n as f64 / opaque.max(1) as f64;
    let r2 = p.radius * p.radius;
    let mut trace = RefineTrace {
        start,
        white: start,
        support_start: 0.0,
        support_end: 0.0,
        iterations: 0,
        refined: false,
    };
    let mut w = start;
    for i in 0..p.max_iter {
        let (mut n, mut sr, mut sb) = (0u64, 0f64, 0f64);
        for c in &chroma {
            let (dr, db) = (f64::from(c[0]) - w[0], f64::from(c[1]) - w[1]);
            if dr * dr + db * db <= r2 {
                n += 1;
                sr += f64::from(c[0]);
                sb += f64::from(c[1]);
            }
        }
        if i == 0 {
            trace.support_start = frac(n);
        }
        if n < need {
            break;
        }
        trace.support_end = frac(n);
        trace.refined = true;
        trace.iterations = i + 1;
        let next = [sr / n as f64, sb / n as f64];
        trace.white = next;
        let moved = (next[0] - w[0]).abs().max((next[1] - w[1]).abs());
        w = next;
        if moved < 1e-6 {
            break;
        }
    }
    trace
}

/// [`refine_white`] from Picasa's own white ([`picasa_white_estimate`],
/// unchanged), for diagnostics. `None` when no pixel counts.
pub fn refine_trace(rgba: &[u8], scale: f64, p: &RefineParams) -> Option<RefineTrace> {
    let white = picasa_white_estimate(rgba, scale.max(1.0))?;
    let start = [f64::from(white[0]) / 128.0, f64::from(white[2]) / 128.0];
    Some(refine_white(rgba, start, p))
}

/// Auto Color with the white refined at full precision: Picasa's white
/// ([`picasa_white_estimate`], unchanged) is the start, [`refine_white`] moves
/// it to the mean chromaticity of the pixels around it, and the gains take that
/// white to the grey of equal luma ([`picasa_cone_gains_f`]). Where the
/// refinement is skipped the result is exactly [`auto_color_sampled`] with
/// `parity`. `None` when no pixel counts or the gains are all 1.0 to four
/// decimals (the value a stored balance keeps). Meant for pixels that are an
/// [`analysis_sample`]: `scale` only places Picasa's 32-bit wrap.
pub fn auto_color_refined(rgba: &[u8], scale: f64, p: &RefineParams) -> Option<NeutralBalance> {
    let t = refine_trace(rgba, scale, p)?;
    if !t.refined {
        return auto_color_sampled(rgba, true, scale);
    }
    let g = picasa_cone_gains_f([t.white[0] * 128.0, 128.0, t.white[1] * 128.0]);
    let tidy = |v: f32| (v * 1e4).round() / 1e4;
    (tidy(g.l) != 1.0 || tidy(g.m) != 1.0 || tidy(g.s) != 1.0).then_some(g)
}

/// Render version 6 Auto Color: [`auto_color_refined`] with [`REFINE_V6`]. It
/// renders with the version 5 parity kernels; only the white differs.
pub fn auto_color_v6(rgba: &[u8], scale: f64) -> Option<NeutralBalance> {
    auto_color_refined(rgba, scale, &REFINE_V6)
}

/// The balance Picasa's neutral colour picker stores for a picked sRGB
/// `sample` (render versions 4 and 5): the picked colour goes straight into
/// the colour stage `0x90eda0` as the white (the `finetune` filters 0x8f7cf0 and
/// 0x8f7ee0 pass their stored colour to it), so the gains are
/// [`picasa_cone_gains`] of the sample, clamped to the stored range
/// `[0.25, 4.0]`. A black or grey sample is the identity.
pub fn picasa_neutral_balance_from_sample(sample: [u8; 3]) -> NeutralBalance {
    let g = picasa_cone_gains(sample.map(u32::from));
    let fix = |v: f32| {
        if v.is_finite() {
            v.clamp(0.25, 4.0)
        } else {
            1.0
        }
    };
    let b = NeutralBalance {
        l: fix(g.l),
        m: fix(g.m),
        s: fix(g.s),
    };
    if sample[0] == sample[1] && sample[1] == sample[2] {
        NeutralBalance::IDENTITY
    } else {
        b
    }
}

/// [`picasa_balance_matrix`] in Picasa's 16.16 fixed point: each entry is
/// `trunc(F * 65536)` (`0xc29990`, a truncating float to integer conversion).
pub(crate) fn picasa_balance_fixed(balance: NeutralBalance) -> [[i64; 3]; 3] {
    picasa_balance_matrix(balance).map(|row| row.map(|v| (f64::from(v) * 65536.0) as i64))
}

/// One pixel through Picasa's fixed-point colour matrix (`0x90eda0`): each
/// output is `(row . rgb) >> 16`, a floor shift, clamped to `0..=255`.
pub(crate) fn picasa_balance_px(f: &[[i64; 3]; 3], px: [u8; 3]) -> [u8; 3] {
    let c = px.map(i64::from);
    let mut out = [0u8; 3];
    for (o, row) in out.iter_mut().zip(f) {
        *o = ((row[0] * c[0] + row[1] * c[1] + row[2] * c[2]) >> 16).clamp(0, 255) as u8;
    }
    out
}

/// [`neutral_balance`], or with `parity` Picasa's colour kernel (render
/// version 4): the gains are cone gains and the matrix of
/// [`picasa_balance_matrix`] is applied to the encoded bytes the way Picasa
/// does ([`picasa_balance_px`]). Alpha is unchanged. Identity gains are an
/// exact no-op.
pub fn neutral_balance_with(buf: &mut [u8], balance: NeutralBalance, parity: bool) {
    if !parity {
        return neutral_balance(buf, balance);
    }
    if balance.is_identity() {
        return;
    }
    let f = picasa_balance_fixed(balance);
    for px in buf.as_chunks_mut::<4>().0 {
        let out = picasa_balance_px(&f, [px[0], px[1], px[2]]);
        px[..3].copy_from_slice(&out);
    }
}

/// Per-pixel Picasa colour kernel on linear RGB for the float path (render
/// version 5). Picasa works on bytes, so the linear value is encoded and
/// rounded to its 8-bit code, put through [`picasa_balance_px`] (the same
/// arithmetic as [`neutral_balance_with`], so versions 4 and 5 agree), and the
/// result decoded again.
pub(crate) fn neutral_balance_parity_rgb(rgb: [f32; 3], f: &[[i64; 3]; 3]) -> [f32; 3] {
    let code = rgb.map(|c| (encode_unit(c.clamp(0.0, 1.0)) * 255.0).round() as u8);
    picasa_balance_px(f, code).map(|v| decode_unit(f32::from(v) / 255.0))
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

/// Render versions 4 and 5 red-eye redness ramps from 0 at this linear `r /
/// max(g, b)`...
///
/// Picasa 3.9 measured (auto red-eye on a flash portrait): inside its pupil
/// footprint every channel goes to grey whatever the ratio, and warm skin
/// outside it (1.6 to 2.0) is left alone. A per-pixel gate cannot see that
/// footprint, so it opens between skin and the pupil's rim: under 2 nothing,
/// from 2.5 the full fix (the palest pupil measured is 3.2 at its centre).
pub const RED_EYE_PARITY_RATIO_LO: f32 = 2.0;
/// ...to 1 at this one. See [`RED_EYE_PARITY_RATIO_LO`].
pub const RED_EYE_PARITY_RATIO_HI: f32 = 2.5;

/// One linear pixel of the render version 4 and 5 red-eye fix, shared by the
/// byte, float and tiled paths. `weight` is `strength * mask`. Pixels under
/// the luminance floor, or with zero redness, are returned unchanged.
/// Otherwise all three channels move toward the grey `(g + b) / 2` by
/// `weight` times `smoothstep(RED_EYE_PARITY_RATIO_LO,
/// RED_EYE_PARITY_RATIO_HI, r / max(g, b))`: Picasa leaves a neutral pupil,
/// not a cyan-tinted one.
pub(crate) fn red_eye_parity_rgb(rgb: [f32; 3], weight: f32) -> [f32; 3] {
    if luminance(rgb) < RED_EYE_MIN_LUMINANCE {
        return rgb;
    }
    let ratio = rgb[0] / rgb[1].max(rgb[2]).max(1.0e-6);
    let t = weight * smoothstep(RED_EYE_PARITY_RATIO_LO, RED_EYE_PARITY_RATIO_HI, ratio);
    if t == 0.0 || t.is_nan() {
        return rgb;
    }
    let grey = (rgb[1] + rgb[2]) * 0.5;
    lerp3(rgb, [grey; 3], t)
}

/// [`red_eye`], or with `parity` the render version 4 kernel: the same
/// regions and feathered mask, the redness gate of [`red_eye_parity_rgb`],
/// and red, green and blue all moved to grey. Alpha is untouched. Position
/// comes from `band` alone, as in [`red_eye`].
pub fn red_eye_with(
    buf: &mut [u8],
    width: u32,
    band: Band,
    strength: f32,
    regions: &[[f32; 4]],
    parity: bool,
) {
    if !parity {
        return red_eye(buf, width, band, strength, regions);
    }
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
    let ellipses = red_eye_ellipses(regions, width as f32, band.full_height as f32);
    for (r, row) in buf.chunks_exact_mut(row_len).enumerate() {
        let py = (band.top as usize + r) as f32 + 0.5;
        for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let mask = red_eye_mask(&ellipses, x as f32 + 0.5, py);
            if mask == 0.0 {
                continue;
            }
            let rgb = [
                srgb_to_linear(px[0]),
                srgb_to_linear(px[1]),
                srgb_to_linear(px[2]),
            ];
            let out = red_eye_parity_rgb(rgb, strength * mask);
            if out != rgb {
                for c in 0..3 {
                    px[c] = linear_to_srgb(out[c]);
                }
            }
        }
    }
}

/// Region rectangles `x, y, w, h` (normalised) as ellipses `cx, cy, rx, ry`
/// in pixels of a `w` by `h` image, as every red-eye kernel reads them.
pub(crate) fn red_eye_ellipses(regions: &[[f32; 4]], w: f32, h: f32) -> Vec<[f32; 4]> {
    regions
        .iter()
        .map(|r| {
            [
                (r[0] + r[2] * 0.5) * w,
                (r[1] + r[3] * 0.5) * h,
                (r[2] * w * 0.5).max(1.0e-3),
                (r[3] * h * 0.5).max(1.0e-3),
            ]
        })
        .collect()
}

/// The red-eye region mask at pixel centre `(fx, fy)`: 1 inside
/// [`RED_EYE_FEATHER_START`] of an ellipse's radius, feathering to 0 at its
/// edge; overlapping ellipses take the maximum.
pub(crate) fn red_eye_mask(ellipses: &[[f32; 4]], fx: f32, fy: f32) -> f32 {
    let mut mask = 0.0f32;
    for e in ellipses {
        let d = ((fx - e[0]) / e[2]).hypot((fy - e[1]) / e[3]);
        mask = mask.max(1.0 - smoothstep(RED_EYE_FEATHER_START, 1.0, d));
    }
    mask
}

/// Smallest blob diameter, in pixels, that [`detect_red_eyes`] accepts.
pub const RED_EYE_DETECT_MIN_PX: u32 = 3;
/// Blob diameter bounds as fractions of the image's short side.
pub const RED_EYE_DETECT_MIN_FRAC: f32 = 0.002;
/// See [`RED_EYE_DETECT_MIN_FRAC`].
pub const RED_EYE_DETECT_MAX_FRAC: f32 = 0.03;
/// Least fill of the bounding circle (blob area over circle area) accepted.
/// Real pupils carry a catchlight, so this is well under 1.
pub const RED_EYE_DETECT_MIN_FILL: f32 = 0.6;
/// Widest bounding-box aspect ratio accepted.
pub const RED_EYE_DETECT_MAX_ASPECT: f32 = 1.6;
/// Most red pixels, as a fraction of the area of a one-diameter ring around
/// the blob's bounding box, that still counts as isolated.
pub const RED_EYE_DETECT_MAX_RING_RED: f32 = 0.15;
/// A pixel seeds a candidate blob at this linear `r / max(g, b)` or more.
/// Flash pupils measured 3.2 to 7.7 at the centre (a pale one at 3.2); warm
/// skin sits at 1.6 to 2.7, so 3 keeps a margin over skin and still catches
/// the pale pupil. Lower than [`RED_EYE_RATIO_LO`] because a seed alone is
/// never enough: every blob must also pass the context tests below.
pub const RED_EYE_DETECT_SEED_RATIO: f32 = 3.0;
/// Blobs are seeded at these ratios in turn, each 1.5 times the last, and a
/// blob already found at a lower ratio is not found again. A strong pupil in
/// red-flushed skin merges with its eyelids at 3 (too big, too ragged, not
/// isolated) and stands alone at 4.5 or 6.75.
pub const RED_EYE_DETECT_SEED_LADDER: [f32; 3] = [
    RED_EYE_DETECT_SEED_RATIO,
    RED_EYE_DETECT_SEED_RATIO * 1.5,
    RED_EYE_DETECT_SEED_RATIO * 2.25,
];
/// A red eye is the retina's red seen through the pupil, with green and blue
/// about equal (the flash pupils measured a median linear `g / b` of 0.47 to
/// 1.16). Orange, gold, brown hair and skin have green well above blue
/// (orange lights and brass measured 2 to 200). A blob whose median linear `g
/// / b` is over this is not a red eye.
pub const RED_EYE_DETECT_MAX_GREEN_BLUE: f32 = 1.25;
/// A pixel is skin-like (lit and warm) when its linear luminance is at least
/// this...
pub const RED_EYE_DETECT_SKIN_MIN_LUMINANCE: f32 = 0.01;
/// ...its linear `r / max(g, b)` is at least this and under
/// [`RED_EYE_DETECT_SEED_RATIO`] (white, grey and blue are under it; skin of
/// any tone under flash is over it)...
pub const RED_EYE_DETECT_SKIN_MIN_RATIO: f32 = 1.15;
/// ...and its linear `g / b` is at least this: skin is red over yellow
/// (pale skin about 1.1, darker skin 1.5 to 1.8), where purple foliage, wine
/// fabric and magenta have blue at or over green.
pub const RED_EYE_DETECT_SKIN_MIN_GREEN_BLUE: f32 = 1.05;
/// Surround: the median linear luminance of the annulus one to two blob
/// diameters from the blob centre, over the blob's mean luminance. A red pupil
/// is usually a hole in a lit face (surround about 1 to 3; a bright pupil in
/// a shaded face measured 0.37); a lamp, fairy light or tail light lights a
/// dark scene (surround about 0 to 0.1). A blob under this is a light and is
/// never a red eye.
pub const RED_EYE_DETECT_MIN_SURROUND: f32 = 0.25;
/// A blob without a partner eye is kept only when its median ratio is at
/// least [`RED_EYE_RATIO_LO`], its annulus is at least
/// [`RED_EYE_DETECT_LONE_SKIN`] skin-like, and it either shows white (see
/// [`RED_EYE_DETECT_MIN_SCLERA`]) or is clearly darker than its surround
/// (surround at least this). Red specks on a hand or lips show no white and
/// are about as bright as the skin round them (surround 1.0 to 1.2).
pub const RED_EYE_DETECT_LONE_SURROUND: f32 = 1.5;
/// See [`RED_EYE_DETECT_LONE_SURROUND`].
pub const RED_EYE_DETECT_LONE_SKIN: f32 = 0.5;
/// Two blobs are a pair of eyes when the larger diameter is at most this many
/// times the smaller...
pub const RED_EYE_DETECT_PAIR_SIZE: f32 = 2.0;
/// ...the centres are this many to [`RED_EYE_DETECT_PAIR_MAX_SPAN`] mean
/// diameters apart (pupils of 4 to 8 mm, 63 mm apart, are 8 to 16, and a
/// blob's red rim widens it)...
pub const RED_EYE_DETECT_PAIR_MIN_SPAN: f32 = 4.0;
/// See [`RED_EYE_DETECT_PAIR_MIN_SPAN`].
pub const RED_EYE_DETECT_PAIR_MAX_SPAN: f32 = 20.0;
/// ...the line between them is no steeper than 45 degrees, and either both
/// show white (see [`RED_EYE_DETECT_MIN_SCLERA`]) and the bridge (the middle
/// 40 percent of that line, the bridge of the nose) is at least this fraction
/// skin-like, or both are strongly red (see [`RED_EYE_DETECT_STRONG_RATIO`]).
pub const RED_EYE_DETECT_BRIDGE_SKIN: f32 = 0.5;
/// A pair of blobs whose median ratios are both at least this (the top rung
/// of [`RED_EYE_DETECT_SEED_LADDER`]) needs neither white nor a skin bridge:
/// flash pupils this red measured 7 to 18 and often show no white (squinting,
/// a shaded face, an overexposed bridge), and the colour, light and shape
/// tests have already removed lamps, orange and texture. It still needs this
/// much skin round the two blobs together (annulus skin fractions summed).
pub const RED_EYE_DETECT_STRONG_RATIO: f32 = RED_EYE_DETECT_SEED_RATIO * 2.25;
/// See [`RED_EYE_DETECT_STRONG_RATIO`].
pub const RED_EYE_DETECT_STRONG_PAIR_SKIN: f32 = 0.5;

/// A blob shows white when at least this fraction of the pixels half a
/// diameter to two diameters from its centre are sclera-like (or a
/// catchlight): linear luminance at least
/// [`RED_EYE_DETECT_SCLERA_MIN_LUMINANCE`] and `r / max(g, b)` under
/// [`RED_EYE_DETECT_SCLERA_MAX_RATIO`]. Red specks in skin, hair and lips
/// measured 0.000; the four flash pupils measured 0.03 to 0.30. This is the
/// eye test that does not depend on skin tone.
pub const RED_EYE_DETECT_MIN_SCLERA: f32 = 0.01;
/// See [`RED_EYE_DETECT_MIN_SCLERA`].
pub const RED_EYE_DETECT_SCLERA_MIN_LUMINANCE: f32 = 0.05;
/// See [`RED_EYE_DETECT_MIN_SCLERA`].
pub const RED_EYE_DETECT_SCLERA_MAX_RATIO: f32 = 1.4;

/// A found pupil's region is sized from the pupil's red extent, grown from
/// its seed blob through 4-connected pixels with linear `r / max(g, b)` at
/// least this (where the render version 4 fix is fully on) and within 1.5
/// seed diameters of the centre. A pale pupil seeds a small blob inside a
/// wider red disc.
pub const RED_EYE_DETECT_EXTENT_RATIO: f32 = RED_EYE_PARITY_RATIO_HI;

/// One candidate blob of [`detect_red_eyes`].
struct EyeBlob {
    /// One seed pixel of the blob (row-major index).
    start: usize,
    /// Bounding-box centre in pixels.
    cx: f32,
    cy: f32,
    /// Longer bounding-box side.
    d: f32,
    /// Median linear `r / max(g, b)` of the blob's pixels.
    ratio: f32,
    /// Annulus median luminance over `lum`.
    surround: f32,
    /// Skin-like fraction of the annulus.
    skin: f32,
    /// Sclera-like fraction from half a diameter to two diameters out.
    sclera: f32,
    /// Ranking score: fill times area.
    score: f32,
}

/// Linear luminance, linear `r / max(g, b)` and linear `g / b` of one RGBA8
/// pixel.
fn red_eye_probe(lut: &[f32], px: &[u8; 4]) -> (f32, f32, f32) {
    let rgb = [
        lut[px[0] as usize],
        lut[px[1] as usize],
        lut[px[2] as usize],
    ];
    (
        luminance(rgb),
        rgb[0] / rgb[1].max(rgb[2]).max(1.0e-6),
        rgb[1] / rgb[2].max(1.0e-6),
    )
}

fn red_eye_skin_like((lum, ratio, green_blue): (f32, f32, f32)) -> bool {
    lum >= RED_EYE_DETECT_SKIN_MIN_LUMINANCE
        && green_blue >= RED_EYE_DETECT_SKIN_MIN_GREEN_BLUE
        && (RED_EYE_DETECT_SKIN_MIN_RATIO..RED_EYE_DETECT_SEED_RATIO).contains(&ratio)
}

/// Pixel count of the pupil extent of `blob`; see
/// [`RED_EYE_DETECT_EXTENT_RATIO`].
fn red_eye_extent(
    probe: &impl Fn(usize) -> (f32, f32, f32),
    w: usize,
    h: usize,
    blob: &EyeBlob,
) -> usize {
    let reach = 1.5 * blob.d;
    let bx0 = (blob.cx - reach).floor().max(0.0) as usize;
    let bx1 = ((blob.cx + reach).ceil() as usize).min(w);
    let by0 = (blob.cy - reach).floor().max(0.0) as usize;
    let by1 = ((blob.cy + reach).ceil() as usize).min(h);
    let bw = bx1 - bx0;
    let mut seen = vec![false; bw * (by1 - by0)];
    let inside = |x: usize, y: usize| {
        (bx0..bx1).contains(&x)
            && (by0..by1).contains(&y)
            && (x as f32 + 0.5 - blob.cx).hypot(y as f32 + 0.5 - blob.cy) <= reach
    };
    let (sx, sy) = (blob.start % w, blob.start / w);
    if !inside(sx, sy) {
        return 0;
    }
    seen[(sy - by0) * bw + sx - bx0] = true;
    let mut stack = vec![(sx, sy)];
    let mut count = 0usize;
    while let Some((x, y)) = stack.pop() {
        count += 1;
        let next = [
            (x.wrapping_sub(1), y),
            (x + 1, y),
            (x, y.wrapping_sub(1)),
            (x, y + 1),
        ];
        for (nx, ny) in next {
            if !inside(nx, ny) || seen[(ny - by0) * bw + nx - bx0] {
                continue;
            }
            let (lum, ratio, _) = probe(ny * w + nx);
            if lum >= RED_EYE_MIN_LUMINANCE && ratio >= RED_EYE_DETECT_EXTENT_RATIO {
                seen[(ny - by0) * bw + nx - bx0] = true;
                stack.push((nx, ny));
            }
        }
    }
    count
}

fn median(v: &mut [f32]) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_unstable_by(f32::total_cmp);
    v[v.len() / 2]
}

/// Heuristic automatic red-eye finder. There is no face detector; it finds
/// compact red blobs and keeps those whose surroundings read as an eye in a
/// face.
///
/// Seeds: pixels with linear `r / max(g, b)` at least each ratio of
/// [`RED_EYE_DETECT_SEED_LADDER`] in turn, above the luminance floor
/// [`RED_EYE_MIN_LUMINANCE`], and not transparent. 4-connected blobs must
/// pass shape tests: diameter (longer bounding-box side) between
/// [`RED_EYE_DETECT_MIN_FRAC`] and [`RED_EYE_DETECT_MAX_FRAC`] of the short
/// side (and at least [`RED_EYE_DETECT_MIN_PX`]); bounding-box aspect under
/// [`RED_EYE_DETECT_MAX_ASPECT`]; fill of the bounding circle at least
/// [`RED_EYE_DETECT_MIN_FILL`]; isolation, meaning seed pixels fill under
/// [`RED_EYE_DETECT_MAX_RING_RED`] of a one-diameter ring around the blob.
///
/// Colour: a blob whose median linear `g / b` is over
/// [`RED_EYE_DETECT_MAX_GREEN_BLUE`] is orange, gold or brown, not a red eye.
///
/// Context: a blob much brighter than its surround (under
/// [`RED_EYE_DETECT_MIN_SURROUND`]) is a light and is dropped. The rest are
/// kept as a pair of eyes (see [`RED_EYE_DETECT_PAIR_SIZE`]: similar size,
/// eye spacing, near level, and both showing white with skin between them or
/// both strongly red), or alone
/// when strongly red, ringed by skin, and showing white or clearly darker
/// than the surround (see [`RED_EYE_DETECT_LONE_SURROUND`]).
///
/// Returns at most [`RED_EYE_MAX_REGIONS`] normalised `x, y, w, h` rectangles
/// (the manual tool's convention), paired eyes before lone ones and larger
/// blobs first when there are too many, then ordered top to bottom, left to
/// right. Each rectangle is centred on the blob and sized so the blob sits
/// inside the region's un-feathered core. Empty for a buffer whose length
/// does not match the dimensions.
pub fn detect_red_eyes(rgba: &[u8], width: u32, height: u32) -> Vec<[f32; 4]> {
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 || rgba.len() != w * h * 4 {
        return Vec::new();
    }
    let short = width.min(height) as f32;
    let min_d = (short * RED_EYE_DETECT_MIN_FRAC).max(RED_EYE_DETECT_MIN_PX as f32);
    let max_d = short * RED_EYE_DETECT_MAX_FRAC;
    if min_d > max_d {
        return Vec::new();
    }
    let lut: Vec<f32> = (0..=255u8).map(srgb_to_linear).collect();
    let pixels = rgba.as_chunks::<4>().0;
    let probe = |i: usize| red_eye_probe(&lut, &pixels[i]);
    let mut blobs: Vec<EyeBlob> = Vec::new();
    for seed in RED_EYE_DETECT_SEED_LADDER {
        // 0 not red, 1 red, 2 red and already in a blob.
        let mut mask = vec![0u8; w * h];
        for (i, (m, px)) in mask.iter_mut().zip(pixels).enumerate() {
            if px[3] == 0 {
                continue;
            }
            let (lum, ratio, _) = probe(i);
            if lum >= RED_EYE_MIN_LUMINANCE && ratio >= seed {
                *m = 1;
            }
        }
        let mut stack: Vec<usize> = Vec::new();
        let mut members: Vec<usize> = Vec::new();
        for start in 0..w * h {
            if mask[start] != 1 {
                continue;
            }
            mask[start] = 2;
            stack.push(start);
            members.clear();
            let (mut x0, mut x1, mut y0, mut y1) = (w, 0usize, h, 0usize);
            while let Some(i) = stack.pop() {
                let (x, y) = (i % w, i / w);
                members.push(i);
                x0 = x0.min(x);
                x1 = x1.max(x);
                y0 = y0.min(y);
                y1 = y1.max(y);
                let mut visit = |j: usize| {
                    if mask[j] == 1 {
                        mask[j] = 2;
                        stack.push(j);
                    }
                };
                if x > 0 {
                    visit(i - 1);
                }
                if x + 1 < w {
                    visit(i + 1);
                }
                if y > 0 {
                    visit(i - w);
                }
                if y + 1 < h {
                    visit(i + w);
                }
            }
            let area = members.len();
            let (bw, bh) = ((x1 - x0 + 1) as f32, (y1 - y0 + 1) as f32);
            let d = bw.max(bh);
            if d < min_d || d > max_d || d / bw.min(bh) > RED_EYE_DETECT_MAX_ASPECT {
                continue;
            }
            let fill = area as f32 / (std::f32::consts::FRAC_PI_4 * d * d);
            if fill < RED_EYE_DETECT_MIN_FILL {
                continue;
            }
            // Isolation: red pixels in the one-diameter ring around the box.
            let pad = d.ceil() as usize;
            let (rx0, rx1) = (x0.saturating_sub(pad), (x1 + pad).min(w - 1));
            let (ry0, ry1) = (y0.saturating_sub(pad), (y1 + pad).min(h - 1));
            let (mut ring, mut ring_red) = (0usize, 0usize);
            for y in ry0..=ry1 {
                for x in rx0..=rx1 {
                    if (x0..=x1).contains(&x) && (y0..=y1).contains(&y) {
                        continue;
                    }
                    ring += 1;
                    ring_red += usize::from(mask[y * w + x] != 0);
                }
            }
            if ring > 0 && ring_red as f32 > RED_EYE_DETECT_MAX_RING_RED * ring as f32 {
                continue;
            }
            let (cx, cy) = ((x0 + x1 + 1) as f32 * 0.5, (y0 + y1 + 1) as f32 * 0.5);
            // Already found at a lower seed ratio.
            if blobs
                .iter()
                .any(|o| (o.cx - cx).hypot(o.cy - cy) < 0.5 * o.d.max(d))
            {
                continue;
            }
            let mut lum_sum = 0.0f32;
            let mut ratios: Vec<f32> = members
                .iter()
                .map(|&i| {
                    let (lum, ratio, _) = probe(i);
                    lum_sum += lum;
                    ratio
                })
                .collect();
            let lum = lum_sum / area as f32;
            let mut green_blue: Vec<f32> = members.iter().map(|&i| probe(i).2).collect();
            if median(&mut green_blue) > RED_EYE_DETECT_MAX_GREEN_BLUE {
                continue;
            }
            // Annulus one to two diameters out: its luminance and skin share.
            let reach = 2.0 * d;
            let ax0 = (cx - reach).floor().max(0.0) as usize;
            let ax1 = ((cx + reach).ceil() as usize).min(w);
            let ay0 = (cy - reach).floor().max(0.0) as usize;
            let ay1 = ((cy + reach).ceil() as usize).min(h);
            let mut ann: Vec<f32> = Vec::new();
            let (mut skin, mut sclera, mut near) = (0usize, 0usize, 0usize);
            for y in ay0..ay1 {
                for x in ax0..ax1 {
                    let r = (x as f32 + 0.5 - cx).hypot(y as f32 + 0.5 - cy);
                    if r < 0.5 * d || r >= reach {
                        continue;
                    }
                    let px = probe(y * w + x);
                    near += 1;
                    sclera += usize::from(
                        px.0 >= RED_EYE_DETECT_SCLERA_MIN_LUMINANCE
                            && px.1 < RED_EYE_DETECT_SCLERA_MAX_RATIO,
                    );
                    if r >= d {
                        ann.push(px.0);
                        skin += usize::from(red_eye_skin_like(px));
                    }
                }
            }
            let sclera = sclera as f32 / near.max(1) as f32;
            let skin = if ann.is_empty() {
                0.0
            } else {
                skin as f32 / ann.len() as f32
            };
            let surround = median(&mut ann) / lum.max(1.0e-6);
            if surround < RED_EYE_DETECT_MIN_SURROUND {
                continue;
            }
            blobs.push(EyeBlob {
                start,
                cx,
                cy,
                d,
                ratio: median(&mut ratios),
                surround,
                skin,
                sclera,
                score: fill * area as f32,
            });
        }
    }
    // Pairs of eyes.
    let mut paired = vec![false; blobs.len()];
    for i in 0..blobs.len() {
        for j in i + 1..blobs.len() {
            let (a, b) = (&blobs[i], &blobs[j]);
            let (dx, dy) = (b.cx - a.cx, b.cy - a.cy);
            let span = dx.hypot(dy) / ((a.d + b.d) * 0.5);
            if a.d.max(b.d) > RED_EYE_DETECT_PAIR_SIZE * a.d.min(b.d)
                || !(RED_EYE_DETECT_PAIR_MIN_SPAN..=RED_EYE_DETECT_PAIR_MAX_SPAN).contains(&span)
                || dy.abs() > dx.abs()
            {
                continue;
            }
            // Two strongly red pupils need only some skin round them.
            let strong = a.ratio.min(b.ratio) >= RED_EYE_DETECT_STRONG_RATIO
                && a.skin + b.skin >= RED_EYE_DETECT_STRONG_PAIR_SKIN;
            if !strong && a.sclera.min(b.sclera) < RED_EYE_DETECT_MIN_SCLERA {
                continue;
            }
            // The bridge: the middle 40 percent of the line between them.
            let steps = (dx.hypot(dy) * 0.4).ceil().max(3.0) as usize;
            let skin = (0..=steps)
                .filter(|&k| {
                    let t = 0.3 + 0.4 * k as f32 / steps as f32;
                    let x = ((a.cx + dx * t) as usize).min(w - 1);
                    let y = ((a.cy + dy * t) as usize).min(h - 1);
                    red_eye_skin_like(probe(y * w + x))
                })
                .count();
            if !strong && (skin as f32) < RED_EYE_DETECT_BRIDGE_SKIN * (steps + 1) as f32 {
                continue;
            }
            paired[i] = true;
            paired[j] = true;
        }
    }
    let mut found: Vec<(bool, f32, [f32; 4])> = blobs
        .iter()
        .zip(&paired)
        .filter(|(b, &pair)| {
            pair || (b.ratio >= RED_EYE_RATIO_LO
                && b.skin >= RED_EYE_DETECT_LONE_SKIN
                && (b.surround >= RED_EYE_DETECT_LONE_SURROUND
                    || b.sclera >= RED_EYE_DETECT_MIN_SCLERA))
        })
        .map(|(b, &pair)| {
            // Region: centred on the box, 1.6 diameters wide so the blob stays
            // inside the 0.75 un-feathered core; kept inside the image. The
            // diameter is the larger of the seed blob's and the pupil
            // extent's (as a disc of the same area).
            let extent = red_eye_extent(&probe, w, h, b);
            let d = b.d.max(2.0 * (extent as f32 / std::f32::consts::PI).sqrt());
            let half = (d * 0.8)
                .max(2.0)
                .min(b.cx)
                .min(b.cy)
                .min(w as f32 - b.cx)
                .min(h as f32 - b.cy);
            let region = [
                (b.cx - half) / w as f32,
                (b.cy - half) / h as f32,
                2.0 * half / w as f32,
                2.0 * half / h as f32,
            ];
            (pair, b.score, region)
        })
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.total_cmp(&a.1)));
    found.truncate(RED_EYE_MAX_REGIONS);
    let mut out: Vec<[f32; 4]> = found.into_iter().map(|(_, _, r)| r).collect();
    out.sort_by(|a, b| (a[1], a[0]).partial_cmp(&(b[1], b[0])).unwrap());
    out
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

/// Picasa-parity film grain (render versions 4 and 5): a one-sided integer
/// multiply on the 8-bit sRGB code, the same factor on R, G and B, alpha
/// untouched. Per pixel `e' = floor(e * (255 - j) / 255)` with `j` uniform in
/// `0..=J`, so grain never brightens a channel, black stays black and a grey
/// pixel stays grey. There is no density term: the mean darkening is the
/// expectation of the multiply plus the floor.
///
/// `J = ceil(127.5 * amount)`, guarded by a small epsilon so exact products
/// (0.2 -> 26, 0.4 -> 51, 1.0 -> 128) do not round up in f32. Picasa stores the
/// grain as `PicnikGrain=1,<a>,<lighten>` with `a` in `0..=50` and
/// `J = ceil(2.55 a)`, so Fotella `amount = a / 50` (the Picasa default 10 is
/// 0.2, and Fotella 1.0 is Picasa 50). `PicnikGrain` is not imported; this
/// mapping is documentation only. Only `lighten = 0` was measured.
///
/// Fitted to Picasa 3.9 exports of a flat-grey wedge at a = 5, 10, 25, 50 (and
/// a GUI holdout at 43.27 and test1 at 10): max mean error 0.144 and max std
/// error 0.123 levels, with no free parameter. Evidence: PicasaToolchain
/// dossier-2026-11-11/editeval/retest-2026-11-15/closeout-refs-2026-11-16/
/// RESULTS.md and grain-measure.out; the model fit in
/// logs-1p0-closeout-2026-11-16/E/FIT.md (candidate e5).
///
/// The noise draw keeps v1's keying, `splitmix64(seed ^ source_id ^ i *
/// 0x9e3779b97f4a7c15)` for pixel index `i`, so the grain is deterministic and
/// follows the source photo. These three helpers are the one parity function,
/// shared by the byte ([`film_grain_with`]), float
/// (`float::effects::film_grain_parity`) and tiled dispatches.
pub(crate) fn film_grain_parity_jmax(amount: f32) -> u32 {
    if amount.is_nan() || amount <= 0.0 {
        return 0;
    }
    (127.5 * amount.min(1.0) as f64 - 1e-4).ceil().max(0.0) as u32
}

/// The grain draw `j` in `0..=jmax` for pixel index `i` (Lemire multiply-shift
/// on the top 32 bits of the SplitMix64 draw; bias below 2^-24).
pub(crate) fn film_grain_parity_j(seed: u64, source_id: u64, i: u64, jmax: u32) -> u32 {
    let random = splitmix64(seed ^ source_id ^ i.wrapping_mul(0x9e3779b97f4a7c15));
    (((random >> 32) * (jmax as u64 + 1)) >> 32) as u32
}

/// `floor(code * (255 - j) / 255)` in exact integer arithmetic.
pub(crate) fn film_grain_parity_code(code: u8, j: u32) -> u8 {
    let j = j.min(255);
    ((code as u32 * (255 - j)) / 255) as u8
}

/// [`film_grain_parity_code`] on one linear-light pixel of the float pipeline:
/// encode each channel to the 8-bit code exactly as `LinearImage::to_srgb8`
/// does (clamp, sRGB OETF, round), apply the integer kernel and decode through
/// the table `LinearImage::from_srgb8` uses, so the float render writes the
/// same bytes as the byte kernel. A channel whose code does not change keeps
/// its float value. Alpha is not touched.
pub(crate) fn film_grain_parity_linear(p: &mut [f32; 4], j: u32) {
    if j == 0 {
        return;
    }
    let table = crate::linear::decode_table();
    for c in p.iter_mut().take(3) {
        let code = (encode_unit(c.clamp(0.0, 1.0)) * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8;
        let out = film_grain_parity_code(code, j);
        if out != code {
            *c = table[out as usize];
        }
    }
}

/// [`film_grain`], or with `parity` the Picasa-parity kernel (render versions 4
/// and 5). Runs on the whole image, numbering pixels across the whole buffer.
pub fn film_grain_with(
    buf: &mut [u8],
    width: u32,
    height: u32,
    amount: f32,
    seed: u64,
    source_id: u64,
    parity: bool,
) {
    if !parity {
        return film_grain(buf, width, height, amount, seed, source_id);
    }
    if amount == 0.0 || !valid_rgba(buf, width, height) {
        return;
    }
    let jmax = film_grain_parity_jmax(amount);
    if jmax == 0 {
        return;
    }
    for (i, px) in buf.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let j = film_grain_parity_j(seed, source_id, i as u64, jmax);
        for c in px.iter_mut().take(3) {
            *c = film_grain_parity_code(*c, j);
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
    retouch_patch_impl(
        buf, width, height, target, source, radius, feather, opacity, false,
    );
}

/// Width of the ring just outside the target disc whose mean the adapted
/// patch matches, in pixels: a tenth of the radius, at least two pixels.
pub fn retouch_ring_width(radius: f64) -> f64 {
    (radius * 0.1).max(2.0)
}

/// The per-channel linear-light shift an adapted patch adds to the copied
/// pixels: the mean of the target ring minus the mean of the copied source
/// over the target disc. Zero when either mean has no pixels behind it.
pub fn retouch_adapt_offset(
    source_sum: [f64; 3],
    source_n: u64,
    ring_sum: [f64; 3],
    ring_n: u64,
) -> [f32; 3] {
    if source_n == 0 || ring_n == 0 {
        return [0.0; 3];
    }
    let mut off = [0.0f32; 3];
    for c in 0..3 {
        off[c] = (ring_sum[c] / ring_n as f64 - source_sum[c] / source_n as f64) as f32;
    }
    off
}

/// [`retouch_patch`] under retouch render version 2: the copied pixels are
/// first shifted so their mean over the target disc equals the mean of the
/// ring of pixels just outside it ([`retouch_ring_width`] wide), in linear
/// light per channel, then feathered in as before. A clone from a darker or
/// lighter part of the photo therefore takes the brightness and colour of the
/// target's surroundings instead of carrying its own. With no ring pixel in
/// the buffer the shift is zero and this is [`retouch_patch`].
#[allow(clippy::too_many_arguments)]
pub fn retouch_patch_adapted(
    buf: &mut [u8],
    width: u32,
    height: u32,
    target: [f64; 2],
    source: [f64; 2],
    radius: f64,
    feather: f32,
    opacity: f32,
) {
    retouch_patch_impl(
        buf, width, height, target, source, radius, feather, opacity, true,
    );
}

#[allow(clippy::too_many_arguments)]
fn retouch_patch_impl(
    buf: &mut [u8],
    width: u32,
    height: u32,
    target: [f64; 2],
    source: [f64; 2],
    radius: f64,
    feather: f32,
    opacity: f32,
    adapt: bool,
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
    // The copied pixel at a centre `(cx, cy)` of the target and its coverage,
    // by bilinear read at the fractional source position.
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

    // Version 2: the shift that makes the copy's mean match the target ring.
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
        for y in ry0..=ry1 {
            for x in rx0..=rx1 {
                let (cx, cy) = (x as f64 + 0.5, y as f64 + 0.5);
                let dist = (cx - target[0]).hypot(cy - target[1]);
                if dist < radius || dist >= outer {
                    continue;
                }
                let i = ((y * w + x) * 4) as usize;
                if buf[i + 3] == 0 {
                    continue;
                }
                for c in 0..3 {
                    ring_sum[c] += srgb_to_linear(buf[i + c]) as f64;
                }
                ring_n += 1;
            }
        }
        offset = retouch_adapt_offset(source_sum, source_n, ring_sum, ring_n);
    }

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
                    src[c] = (src[c] + offset[c]).clamp(0.0, 1.0);
                }
            }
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

pub(crate) fn map_linear_rgb(buf: &mut [u8], mut map: impl FnMut([f32; 3]) -> [f32; 3]) {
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

pub(crate) fn linear_to_srgb(v: f32) -> u8 {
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

// ---------------------------------------------------------------------------
// Stylise effects (Picasa tabs 4 and 5): Infrared Film, Heat Map, Duo-Tone,
// Pencil Sketch, Neon and Comic Book. Each takes an `amount` in `[0, 1]` that
// blends the effect over the photo in linear light; zero is an exact no-op and
// one is the tile. The arguments of Picasa's own filter lines are not decoded,
// so every look here is a reconstruction from the effect's description.
// ---------------------------------------------------------------------------

/// A linear pixel with every channel finite; a non-finite pixel reads as black.
pub(crate) fn finite_rgb(rgb: [f32; 3]) -> [f32; 3] {
    if rgb.iter().all(|v| v.is_finite()) {
        rgb
    } else {
        [0.0; 3]
    }
}

/// The encoded value of a linear channel, clamped to `[0, 1]` first.
pub(crate) fn enc_unit(v: f32) -> f32 {
    encode_unit(v.clamp(0.0, 1.0))
}

/// The encoded luma of a linear pixel in `[0, 1]`: the Rec.709 luminance of the
/// pixel clamped to `[0, 1]`, then encoded. A non-finite pixel reads as black.
pub(crate) fn encoded_luma(rgb: [f32; 3]) -> f32 {
    enc_unit(luminance(finite_rgb(rgb).map(|v| v.clamp(0.0, 1.0))))
}

/// Infrared Film on one linear pixel: false-colour infrared. Foliage reflects
/// near infrared, so green is lifted and blue is cut: the encoded mix
/// `1.3 g + 0.15 r - 0.6 b + 0.1` sets a bright base for greens and a dark one
/// for sky, with a faint warm cast, blended in by `amount`.
pub(crate) fn infrared_rgb(rgb: [f32; 3], amount: f32) -> [f32; 3] {
    let rgb = finite_rgb(rgb);
    let e = rgb.map(enc_unit);
    let l = (1.3 * e[1] + 0.15 * e[0] - 0.6 * e[2] + 0.1).clamp(0.0, 1.0);
    let out = [(l * 1.04).min(1.0), l, l * 0.94].map(decode_unit);
    lerp3(rgb, out, amount)
}

/// The thermal gradient of Heat Map: blue, cyan, green, yellow, red, in
/// encoded colour.
const HEAT_STOPS: [[f32; 3]; 5] = [
    [0.0, 0.0, 1.0],
    [0.0, 1.0, 1.0],
    [0.0, 1.0, 0.0],
    [1.0, 1.0, 0.0],
    [1.0, 0.0, 0.0],
];

/// Heat Map on one linear pixel: the encoded luma picks a point on the
/// gradient, cold (dark) to hot (bright).
pub(crate) fn heat_map_rgb(rgb: [f32; 3], amount: f32) -> [f32; 3] {
    let rgb = finite_rgb(rgb);
    let t = encoded_luma(rgb) * 4.0;
    let i = (t.floor() as usize).min(3);
    let f = t - i as f32;
    let (a, b) = (HEAT_STOPS[i], HEAT_STOPS[i + 1]);
    let out = lerp3(a, b, f).map(decode_unit);
    lerp3(rgb, out, amount)
}

/// Duo-Tone's dark colour, `004488`, and light colour, `ffff00`, in encoded
/// units.
const DUO_DARK: [f32; 3] = [0.0, 68.0 / 255.0, 136.0 / 255.0];
const DUO_LIGHT: [f32; 3] = [1.0, 1.0, 0.0];

/// Duo-Tone on one linear pixel: the encoded luma blends from the dark colour
/// to the light colour.
pub(crate) fn duo_tone_rgb(rgb: [f32; 3], amount: f32) -> [f32; 3] {
    let rgb = finite_rgb(rgb);
    let out = lerp3(DUO_DARK, DUO_LIGHT, encoded_luma(rgb)).map(decode_unit);
    lerp3(rgb, out, amount)
}

/// Infrared Film on RGBA8 bytes. Pixel-local; zero `amount` is an exact no-op.
pub fn infrared(buf: &mut [u8], amount: f32) {
    if amount == 0.0 {
        return;
    }
    map_linear_rgb(buf, |rgb| infrared_rgb(rgb, amount));
}

/// Heat Map on RGBA8 bytes. Pixel-local; zero `amount` is an exact no-op.
pub fn heat_map(buf: &mut [u8], amount: f32) {
    if amount == 0.0 {
        return;
    }
    map_linear_rgb(buf, |rgb| heat_map_rgb(rgb, amount));
}

/// Duo-Tone on RGBA8 bytes. Pixel-local; zero `amount` is an exact no-op.
pub fn duo_tone(buf: &mut [u8], amount: f32) {
    if amount == 0.0 {
        return;
    }
    map_linear_rgb(buf, |rgb| duo_tone_rgb(rgb, amount));
}

/// Box radius, in pixels, of the blur Pencil Sketch dodges by on a `width` by
/// `height` frame: 2 on a small frame, growing with the long side.
pub fn sketch_radius(width: u32, height: u32) -> u32 {
    ((0.004 * f64::from(width.max(height))).round() as u32).max(2)
}

/// The Pencil Sketch plane value of a linear pixel: the inverted encoded luma.
pub(crate) fn sketch_inverse(rgb: [f32; 3]) -> f32 {
    1.0 - encoded_luma(rgb)
}

/// Pencil Sketch on one linear pixel: the colour dodge of the encoded luma `g`
/// by the blurred inverse `b`, `g / (1 - b)` capped at 1, written to all three
/// channels and blended in by `amount`. A flat area dodges to white; an edge
/// keeps a dark line.
pub(crate) fn sketch_rgb(rgb: [f32; 3], blurred_inverse: f32, amount: f32) -> [f32; 3] {
    let rgb = finite_rgb(rgb);
    let g = encoded_luma(rgb);
    let den = 1.0 - blurred_inverse.clamp(0.0, 1.0);
    let v = if den <= 1.0e-4 {
        1.0
    } else {
        (g / den).min(1.0)
    };
    lerp3(rgb, [decode_unit(v); 3], amount)
}

/// The Sobel gradient magnitude at `(x, y)` of the encoded luma plane
/// `luma`, `width` by `height`, edges clamped. Shared by the byte, float and
/// tiled kernels through [`sobel_window`].
fn sobel_at(luma: &[f32], width: usize, height: usize, x: usize, y: usize) -> f32 {
    let mut win = [[0.0f32; 3]; 3];
    for (dy, row) in win.iter_mut().enumerate() {
        for (dx, v) in row.iter_mut().enumerate() {
            let sx = (x as isize + dx as isize - 1).clamp(0, width as isize - 1) as usize;
            let sy = (y as isize + dy as isize - 1).clamp(0, height as isize - 1) as usize;
            *v = luma[sy * width + sx];
        }
    }
    sobel_window(win)
}

/// The Sobel gradient magnitude of a 3 by 3 window of encoded luma, rows top
/// to bottom. A step of `s` between two flat areas reads `4 s` on the pixel
/// beside it.
pub(crate) fn sobel_window(w: [[f32; 3]; 3]) -> f32 {
    let gx = (w[0][2] + 2.0 * w[1][2] + w[2][2]) - (w[0][0] + 2.0 * w[1][0] + w[2][0]);
    let gy = (w[2][0] + 2.0 * w[2][1] + w[2][2]) - (w[0][0] + 2.0 * w[0][1] + w[0][2]);
    (gx * gx + gy * gy).sqrt()
}

/// Neon on one linear pixel given its Sobel magnitude `mag`: glowing red edges
/// on black, the edge strength `e = min(1, 0.75 mag)` driving red and a white
/// hot core, blended in by `amount`. A flat area goes black.
pub(crate) fn neon_rgb(rgb: [f32; 3], mag: f32, amount: f32) -> [f32; 3] {
    let rgb = finite_rgb(rgb);
    let e = (mag * 0.75).clamp(0.0, 1.0);
    let core = e * e * e * 0.35;
    lerp3(rgb, [e, core, core].map(decode_unit), amount)
}

/// Levels per channel of the Comic Book posterise.
pub const COMIC_LEVELS: u8 = 4;

/// Comic Book on one linear pixel given its Sobel magnitude `mag`: the colour
/// posterised to [`COMIC_LEVELS`] levels, darkened to black along edges by
/// `smoothstep(0.6, 1.4, mag)`, blended in by `amount`.
pub(crate) fn comic_rgb(rgb: [f32; 3], mag: f32, amount: f32) -> [f32; 3] {
    let rgb = finite_rgb(rgb);
    let ink = 1.0 - smoothstep(0.6, 1.4, mag);
    let out = posterize_rgb(rgb, COMIC_LEVELS).map(|v| v * ink);
    lerp3(rgb, out, amount)
}

/// The linear RGB plane of an RGBA8 buffer.
pub(crate) fn linear_plane(buf: &[u8]) -> Vec<[f32; 3]> {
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

/// The Sobel magnitude of every pixel of a linear RGB plane.
pub(crate) fn sobel_field(plane: &[[f32; 3]], width: usize, height: usize) -> Vec<f32> {
    let luma: Vec<f32> = plane.iter().map(|&p| encoded_luma(p)).collect();
    let mut out = Vec::with_capacity(luma.len());
    for y in 0..height {
        for x in 0..width {
            out.push(sobel_at(&luma, width, height, x, y));
        }
    }
    out
}

/// The blurred inverted-luma plane Pencil Sketch dodges by: three box passes at
/// [`sketch_radius`].
pub(crate) fn sketch_blur(plane: &[[f32; 3]], width: usize, height: usize) -> Vec<[f32; 3]> {
    let mut inv: Vec<[f32; 3]> = plane.iter().map(|&p| [sketch_inverse(p); 3]).collect();
    let mut scratch = vec![[0.0f32; 3]; width * height];
    let r = sketch_radius(width as u32, height as u32) as usize;
    for _ in 0..3 {
        box_blur(&mut inv, width, height, r, &mut scratch);
    }
    inv
}

/// Whether `buf` is a non-empty `width` by `height` RGBA8 buffer.
pub(crate) fn stylise_buf_ok(buf: &[u8], width: u32, height: u32) -> bool {
    width != 0 && height != 0 && buf.len() == width as usize * height as usize * 4
}

/// Pencil Sketch on RGBA8 bytes: a neighbourhood op that reads the blurred
/// inverse across rows, so a whole-buffer pass, never banded. Zero `amount` is
/// an exact no-op.
pub fn pencil_sketch(buf: &mut [u8], width: u32, height: u32, amount: f32) {
    if amount == 0.0 || !stylise_buf_ok(buf, width, height) {
        return;
    }
    let (w, h) = (width as usize, height as usize);
    let plane = linear_plane(buf);
    let blurred = sketch_blur(&plane, w, h);
    for ((px, p), b) in buf
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(&plane)
        .zip(&blurred)
    {
        let out = sketch_rgb(*p, b[0], amount);
        for c in 0..3 {
            px[c] = linear_to_srgb(out[c]);
        }
    }
}

/// Neon on RGBA8 bytes: a one-pixel neighbourhood op, a whole-buffer pass,
/// never banded. Zero `amount` is an exact no-op.
pub fn neon(buf: &mut [u8], width: u32, height: u32, amount: f32) {
    if amount == 0.0 || !stylise_buf_ok(buf, width, height) {
        return;
    }
    let plane = linear_plane(buf);
    let field = sobel_field(&plane, width as usize, height as usize);
    for ((px, p), m) in buf
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(&plane)
        .zip(&field)
    {
        let out = neon_rgb(*p, *m, amount);
        for c in 0..3 {
            px[c] = linear_to_srgb(out[c]);
        }
    }
}

/// Comic Book on RGBA8 bytes: a one-pixel neighbourhood op, a whole-buffer
/// pass, never banded. Zero `amount` is an exact no-op.
pub fn comic_book(buf: &mut [u8], width: u32, height: u32, amount: f32) {
    if amount == 0.0 || !stylise_buf_ok(buf, width, height) {
        return;
    }
    let plane = linear_plane(buf);
    let field = sobel_field(&plane, width as usize, height as usize);
    for ((px, p), m) in buf
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(&plane)
        .zip(&field)
    {
        let out = comic_rgb(*p, *m, amount);
        for c in 0..3 {
            px[c] = linear_to_srgb(out[c]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat_rgba(c: [u8; 3], count: usize) -> Vec<u8> {
        (0..count).flat_map(|_| [c[0], c[1], c[2], 255]).collect()
    }

    #[test]
    fn picasa_white_estimate_is_a_truncated_ratio_centroid_with_green_fixed() {
        // (140, 128, 117): a = 12*32/128 + 32 = 35, b = trunc(-11*32/117) + 32 = 29,
        // so the centroid is (+3, -3) cells: red 35 * 4 = 140, blue 4096 / 35 = 117.
        let px = flat_rgba([140, 128, 117], 400);
        assert_eq!(picasa_white_estimate(&px, 1.0), Some([140, 128, 117]));
        // A mirrored cast: red (c = -3) 4096 / 35 = 117, blue (c = +3) 140.
        let px = flat_rgba([117, 128, 140], 400);
        assert_eq!(picasa_white_estimate(&px, 1.0), Some([117, 128, 140]));
        // Less than one cell off neutral truncates to neutral.
        let px = flat_rgba([129, 128, 128], 400);
        assert_eq!(picasa_white_estimate(&px, 1.0), Some([128, 128, 128]));
    }

    #[test]
    fn picasa_white_estimate_counts_only_neutral_ish_opaque_pixels() {
        // Green outside 32..=224, a channel at twice green or more, and alpha 0
        // are all skipped; with nothing left there is no estimate.
        let mut px = flat_rgba([30, 31, 29], 50);
        px.extend(flat_rgba([230, 225, 220], 50));
        px.extend(flat_rgba([200, 100, 120], 50));
        px.extend(flat_rgba([120, 100, 200], 50));
        px.extend((0..50).flat_map(|_| [140u8, 128, 117, 0]));
        assert_eq!(picasa_white_estimate(&px, 1.0), None);
        // Counted pixels around them decide alone.
        px.extend(flat_rgba([140, 128, 117], 400));
        assert_eq!(picasa_white_estimate(&px, 1.0), Some([140, 128, 117]));
        // A cast beyond the weight window (ratio 1.95: cell 62, weight 0) is not seen.
        assert_eq!(
            picasa_white_estimate(&flat_rgba([250, 128, 65], 400), 1.0),
            None
        );
    }

    #[test]
    fn picasa_white_estimate_reproduces_the_32_bit_overflow_of_a_huge_central_cell() {
        // 300 neutral pixels and 100 at (140, 128, 128). At scale 1 the neutral
        // cell dominates and the centroid truncates to neutral. Scaled to a
        // 6 million pixel centre the product wraps past 2^32, the cell nearly
        // vanishes, and the off-centre cell pulls the white to 132.
        let mut px = flat_rgba([128, 128, 128], 300);
        px.extend(flat_rgba([140, 128, 128], 100));
        assert_eq!(picasa_white_estimate(&px, 1.0), Some([128, 128, 128]));
        assert_eq!(picasa_white_estimate(&px, 20_000.0), Some([132, 128, 128]));
        assert_eq!(auto_color_sampled(&px, true, 1.0), None);
        assert!(auto_color_sampled(&px, true, 20_000.0).is_some());
    }

    #[test]
    fn analysis_scale_is_the_source_pixels_per_sample_pixel() {
        assert_eq!(analysis_scale(1000, 1000, 4_000_000), 1.0);
        assert_eq!(analysis_scale(640, 480, 640 * 480 * 4), 1.0);
        let (w, h) = (4032u32, 3024u32);
        let (sw, sh, _) = analysis_sample(w, h, &vec![0u8; (w * h * 4) as usize]);
        let want = f64::from(w) * f64::from(h) / (f64::from(sw) * f64::from(sh));
        assert!((analysis_scale(w, h, (w * h * 4) as usize) - want).abs() < 1e-9);
        assert!(want > 15.0 && want < 17.0, "k = 4: {want}");
    }

    #[test]
    fn analysis_scale_is_one_when_the_buffer_does_not_match_the_dimensions() {
        // analysis_sample returns such a buffer unsampled, so the scale must
        // not claim a subsample that did not happen.
        let (w, h) = (4032u32, 3024u32);
        let full = (w * h * 4) as usize;
        assert!(analysis_scale(w, h, full) > 15.0);
        for len in [0, 4, full - 4, full + 4] {
            assert_eq!(analysis_scale(w, h, len), 1.0, "len {len}");
            let buf = vec![0u8; len];
            let (sw, sh, px) = analysis_sample(w, h, &buf);
            assert_eq!((sw, sh, px.len()), (w, h, len));
        }
    }

    #[test]
    fn analysis_helpers_treat_every_malformed_buffer_as_unsampled_without_overflow() {
        // Zero dimensions, lengths that are not a multiple of four, short and
        // long buffers, and u32::MAX sides (w * h * 4 overflows u64) with a
        // tiny buffer: borrowed data, scale 1.0, nothing sized by w * h.
        let cases: [(u32, u32, usize); 9] = [
            (0, 0, 0),
            (0, 4032, 16),
            (4032, 0, 16),
            (4032, 3024, 4032 * 3024 * 4 - 1),
            (4032, 3024, 4032 * 3024 * 4 + 3),
            (4032, 3024, 4),
            (u32::MAX, u32::MAX, 16),
            (u32::MAX, 2, 8),
            (65536, 65536, 7),
        ];
        for (w, h, len) in cases {
            let buf = vec![0u8; len];
            assert_eq!(analysis_scale(w, h, len), 1.0, "{w}x{h} len {len}");
            let (sw, sh, px) = analysis_sample(w, h, &buf);
            assert_eq!((sw, sh, px.len()), (w, h, len), "{w}x{h} len {len}");
            assert!(matches!(px, std::borrow::Cow::Borrowed(_)), "{w}x{h}");
        }
    }

    #[test]
    fn auto_color_is_none_for_a_neutral_photo_and_no_dead_band_otherwise() {
        assert_eq!(auto_color(&flat_rgba([90, 90, 90], 100)), None);
        assert_eq!(auto_color(&[]), None);
        // Picasa corrects a small cast as it corrects a large one: one
        // cell (3 %) is already a stored balance.
        let b = auto_color(&flat_rgba([132, 128, 128], 400)).expect("a one-cell cast is corrected");
        assert!(b.l < 1.0 && b.s > 1.0, "{b:?}");
    }

    #[test]
    fn auto_color_gains_take_the_white_to_the_grey_of_equal_luma() {
        // The gains are (A grey) / (A white) in Picasa's cone space, so the
        // fixed-point matrix maps the white estimate itself onto its luma
        // (140 * 77 + 128 * 151 + 117 * 28) >> 8 = 130, within one level.
        let px = flat_rgba([140, 128, 117], 400);
        let b = auto_color(&px).unwrap();
        assert!(b.l < 1.0 && b.s > 1.0, "{b:?}");
        let mut out = px.clone();
        neutral_balance_with(&mut out, b, true);
        for c in 0..3 {
            assert!((i32::from(out[c]) - 130).abs() <= 1, "{:?}", &out[..4]);
        }
        assert_eq!(out[3], 255);
    }

    #[test]
    fn picasa_picker_takes_the_picked_colour_to_its_luma_and_greys_to_identity() {
        // Picasa's picker feeds the picked colour to the colour stage as the
        // white: (200, 150, 100) lands on its luma, (150 * 151 + 200 * 77 +
        // 100 * 28) >> 8 = 159.
        let b = picasa_neutral_balance_from_sample([200, 150, 100]);
        assert!(b.l < 1.0 && b.s > 1.0, "{b:?}");
        let mut px = [200u8, 150, 100, 255];
        neutral_balance_with(&mut px, b, true);
        for c in 0..3 {
            assert!((i32::from(px[c]) - 159).abs() <= 1, "{px:?}");
        }
        assert_eq!(
            picasa_neutral_balance_from_sample([90, 90, 90]),
            NeutralBalance::IDENTITY
        );
        let extreme = picasa_neutral_balance_from_sample([255, 0, 0]);
        assert!([extreme.l, extreme.m, extreme.s]
            .iter()
            .all(|g| (0.25..=4.0).contains(g)));
    }

    #[test]
    fn auto_color_below_parity_stores_the_bradford_gains_of_the_same_white() {
        let px = flat_rgba([140, 128, 117], 400);
        let b = auto_color_with(&px, false).unwrap();
        assert_eq!(b, neutral_balance_from_sample([140, 128, 117]));
        assert_eq!(auto_color_with(&px, true), auto_color(&px));
    }

    #[test]
    fn picasa_balance_matrix_is_near_identity_for_unit_gains_and_a_no_op_for_identity() {
        let f = picasa_balance_matrix(NeutralBalance::IDENTITY);
        for (i, row) in f.iter().enumerate() {
            for (j, v) in row.iter().enumerate() {
                let want = if i == j { 1.0 } else { 0.0 };
                assert!((v - want).abs() < 1e-5, "f[{i}][{j}] = {v}");
            }
        }
        let src: Vec<u8> = (0..=255u8).flat_map(|v| [v, 255 - v, v / 2, 200]).collect();
        let mut out = src.clone();
        neutral_balance_with(&mut out, NeutralBalance::IDENTITY, true);
        assert_eq!(out, src);
    }

    #[test]
    fn neutral_balance_with_keeps_the_bradford_kernel_below_parity() {
        let b = NeutralBalance {
            l: 0.95,
            m: 1.02,
            s: 1.1,
        };
        let src: Vec<u8> = (0..=255u8).flat_map(|v| [v, 255 - v, v / 2, 200]).collect();
        let mut old = src.clone();
        neutral_balance(&mut old, b);
        let mut with = src.clone();
        neutral_balance_with(&mut with, b, false);
        assert_eq!(with, old);
        let mut parity = src.clone();
        neutral_balance_with(&mut parity, b, true);
        assert_ne!(parity, old);
        assert!(parity.chunks(4).all(|p| p[3] == 200));
    }

    #[test]
    fn picasa_cone_matrix_inverse_matches_the_float_inverse() {
        let a = picasa_rgb_to_cone();
        for (i, row) in PICASA_CONE_TO_RGB.iter().enumerate() {
            for j in 0..3 {
                let acc: f64 = row
                    .iter()
                    .zip(&a)
                    .map(|(m, a_row)| f64::from(*m) * f64::from(a_row[j]))
                    .sum();
                let want = if i == j { 1.0 } else { 0.0 };
                assert!((acc - want).abs() < 1e-5, "M A [{i}][{j}] = {acc}");
            }
        }
    }

    #[test]
    fn color_temperature_parity_cool_side_is_affine_and_starts_at_the_step() {
        let step = color_temperature_parity_gains(-1e-4);
        // Inside the dead zone and on the warm side: the per-channel gains.
        assert_eq!(
            color_temperature_parity_kernel(-0.009),
            CtParity::Gains(step)
        );
        assert_eq!(
            color_temperature_parity_kernel(0.5),
            CtParity::Gains(color_temperature_parity_gains(0.5))
        );
        // At -0.01 the affine map is exactly the step: diagonal, no offset.
        let CtParity::Affine(m) = color_temperature_parity_kernel(-CT_PARITY_DEAD_ZONE) else {
            panic!("cool side is affine");
        };
        for (c, row) in m.iter().enumerate() {
            for (j, v) in row.iter().enumerate() {
                let want = if j == c { step[c] } else { 0.0 };
                assert!((v - want).abs() < 1e-6, "m[{c}][{j}] = {v}");
            }
        }
        // At -1 blue feeds red negatively and green feeds blue (Picasa's ramp).
        let CtParity::Affine(m) = color_temperature_parity_kernel(-1.0) else {
            panic!("cool side is affine");
        };
        assert!(m[0][2] < -0.15 && m[2][1] > 0.05 && m[2][2] > 1.6, "{m:?}");
        // Cross terms reach a channel that is 0 in the input.
        let lin = |e: f32| ((e + 0.055) / 1.055).powf(2.4);
        let out = color_temperature_parity_rgb([0.0, lin(0.5), 0.0], &CtParity::Affine(m));
        assert!(out[2] > 0.0, "{out:?}");
    }

    #[test]
    fn color_temperature_parity_gains_are_one_at_zero_and_step_next_to_it() {
        for g in color_temperature_parity_gains(0.0) {
            assert!((g - 1.0).abs() < 1e-6, "{g}");
        }
        // Picasa's step: the same gains for +-1e-4 and +-0.01, not 1.
        assert_eq!(
            color_temperature_parity_gains(1e-4),
            color_temperature_parity_gains(-1e-4)
        );
        assert_eq!(
            color_temperature_parity_gains(0.005),
            color_temperature_parity_gains(-0.009)
        );
        assert!((color_temperature_parity_gains(1e-4)[0] - 1.0).abs() > 0.01);
    }

    #[test]
    fn shadows_parity_black_point_is_the_slider_and_one_is_black() {
        // 0.5 of encoded 0.75 -> (0.75 - 0.5) / 0.5 = 0.5 encoded.
        let lin = |e: f32| ((e + 0.055) / 1.055).powf(2.4);
        let out = shadows_parity_rgb([lin(0.75); 3], 0.5);
        assert!((out[0] - lin(0.5)).abs() < 1e-5, "{out:?}");
        assert_eq!(shadows_parity_rgb([0.9; 3], 1.0), [0.0; 3]);
        assert_eq!(shadows_parity_rgb([0.9; 3], 1.5), [0.0; 3]);
    }

    #[test]
    fn fill_light_parity_is_monotonic_at_full_amount() {
        // Sweep linear luminance 0..=1 on a grey ramp at the top of the slider:
        // a brighter input never comes out darker.
        let steps = 4096;
        let mut last = -1.0f32;
        for i in 0..=steps {
            let y = i as f32 / steps as f32;
            let out = fill_light_parity_rgb([y; 3], 1.0)[0];
            assert!(out >= last, "y {y}: {out} fell below {last}");
            last = out;
        }
        assert!((last - 1.0).abs() < 1e-4, "white stays white: {last}");
    }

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

    const SKIN: [u8; 4] = [220, 170, 140, 255];
    const PUPIL: [u8; 4] = [200, 30, 30, 255];

    fn skin(w: u32, h: u32) -> Vec<u8> {
        SKIN.iter()
            .copied()
            .cycle()
            .take((w * h * 4) as usize)
            .collect()
    }

    fn paint(buf: &mut [u8], w: u32, cx: f32, cy: f32, r: f32, c: [u8; 4]) {
        for (i, px) in buf.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (x, y) = ((i as u32 % w) as f32 + 0.5, (i as u32 / w) as f32 + 0.5);
            if (x - cx).hypot(y - cy) <= r {
                px.copy_from_slice(&c);
            }
        }
    }

    #[test]
    fn detect_red_eyes_finds_two_discs_and_the_fix_changes_only_them() {
        let (w, h) = (640u32, 480u32);
        let discs = [(160.0f32, 200.0f32), (480.0, 210.0)];
        let mut img = skin(w, h);
        for (cx, cy) in discs {
            paint(&mut img, w, cx, cy, 6.0, PUPIL);
        }
        let regions = detect_red_eyes(&img, w, h);
        assert_eq!(regions.len(), 2, "{regions:?}");
        for (region, (cx, cy)) in regions.iter().zip(discs) {
            let (rx, ry) = (
                (region[0] + region[2] / 2.0) * w as f32,
                (region[1] + region[3] / 2.0) * h as f32,
            );
            assert!(
                (rx - cx).abs() <= 2.0 && (ry - cy).abs() <= 2.0,
                "{region:?} vs {cx},{cy}"
            );
        }
        let mut fixed = img.clone();
        red_eye(&mut fixed, w, Band::whole(h), 1.0, &regions);
        for (i, (a, b)) in img
            .as_chunks::<4>()
            .0
            .iter()
            .zip(fixed.as_chunks::<4>().0)
            .enumerate()
        {
            let (x, y) = ((i as u32 % w) as f32 + 0.5, (i as u32 / w) as f32 + 0.5);
            let inside = discs.iter().any(|(cx, cy)| (x - cx).hypot(y - cy) <= 6.0);
            if inside {
                let lin = |v: u8| srgb_to_linear(v);
                assert!(
                    lin(b[0]) < 2.0 * lin(b[1]).max(lin(b[2])),
                    "disc pixel {i} still red: {b:?}"
                );
            } else {
                assert_eq!(a, b, "pixel {i} outside the discs changed");
            }
        }
    }

    #[test]
    fn detect_red_eyes_finds_nothing_in_a_red_free_image() {
        let mut img = skin(640, 480);
        paint(&mut img, 640, 300.0, 200.0, 7.0, [40, 40, 40, 255]);
        paint(&mut img, 640, 100.0, 100.0, 6.0, [230, 150, 120, 255]);
        assert!(detect_red_eyes(&img, 640, 480).is_empty());
        assert!(detect_red_eyes(&img, 640, 479).is_empty(), "bad length");
    }

    #[test]
    fn detect_red_eyes_ignores_large_red_objects_and_elongated_ones() {
        let (w, h) = (640u32, 480u32);
        // A red square covering 30 percent of the image.
        let side = ((w * h) as f32 * 0.3).sqrt() as u32;
        let mut img = skin(w, h);
        for y in 50..50 + side {
            for x in 50..50 + side {
                let i = ((y * w + x) * 4) as usize;
                img[i..i + 4].copy_from_slice(&PUPIL);
            }
        }
        assert!(detect_red_eyes(&img, w, h).is_empty());
        // A thin red bar of eye size is not round.
        let mut bar = skin(w, h);
        for y in 200..206 {
            for x in 300..330 {
                let i = ((y * w + x) * 4) as usize;
                bar[i..i + 4].copy_from_slice(&PUPIL);
            }
        }
        assert!(detect_red_eyes(&bar, w, h).is_empty());
        // A pupil-sized dot beside a big red object is not isolated.
        let mut near = img.clone();
        paint(&mut near, w, 50.0 + side as f32 + 10.0, 100.0, 5.0, PUPIL);
        assert!(detect_red_eyes(&near, w, h).is_empty());
    }

    #[test]
    fn detect_red_eyes_uses_q6_shape_and_isolation_limits() {
        assert_eq!(RED_EYE_DETECT_MIN_FRAC, 0.002);
        assert_eq!(RED_EYE_DETECT_MAX_FRAC, 0.03);
        assert_eq!(RED_EYE_DETECT_MAX_ASPECT, 1.6);
        assert_eq!(RED_EYE_DETECT_MIN_FILL, 0.60);
        assert_eq!(RED_EYE_DETECT_MAX_RING_RED, 0.15);
    }

    /// Paint the axis-aligned box `x0..x1` by `y0..y1` (pixel indices).
    fn rect(buf: &mut [u8], w: u32, (x0, y0): (u32, u32), (x1, y1): (u32, u32), c: [u8; 4]) {
        for y in y0..y1 {
            for x in x0..x1 {
                let i = ((y * w + x) * 4) as usize;
                buf[i..i + 4].copy_from_slice(&c);
            }
        }
    }

    /// A flash eye at `(cx, cy)`: white sclera either side (when `sclera`), a
    /// dark iris of radius 9 and a red pupil of radius 5.
    fn eye(buf: &mut [u8], w: u32, (cx, cy): (u32, u32), pupil: [u8; 4], sclera: bool) {
        if sclera {
            rect(
                buf,
                w,
                (cx - 18, cy - 5),
                (cx + 18, cy + 5),
                [225, 225, 220, 255],
            );
        }
        paint(buf, w, cx as f32, cy as f32, 9.0, [70, 50, 45, 255]);
        paint(buf, w, cx as f32, cy as f32, 5.0, pupil);
    }

    fn flat(w: u32, h: u32, c: [u8; 4]) -> Vec<u8> {
        c.iter()
            .copied()
            .cycle()
            .take((w * h * 4) as usize)
            .collect()
    }

    fn centres(regions: &[[f32; 4]], w: u32, h: u32) -> Vec<(f32, f32)> {
        regions
            .iter()
            .map(|r| {
                (
                    (r[0] + r[2] / 2.0) * w as f32,
                    (r[1] + r[3] / 2.0) * h as f32,
                )
            })
            .collect()
    }

    /// A pale pupil (linear r / max(g, b) about 3.4, under the lone-eye
    /// RED_EYE_RATIO_LO) is found only as one of a pair of eyes with white
    /// showing and skin between them.
    #[test]
    fn detect_red_eyes_finds_a_pale_pupil_pair_but_not_one_pale_pupil() {
        const PALE: [u8; 4] = [125, 62, 70, 255];
        let (w, h) = (640u32, 480u32);
        let lin = |v: u8| srgb_to_linear(v);
        let ratio = lin(PALE[0]) / lin(PALE[1]).max(lin(PALE[2]));
        assert!(
            ratio > RED_EYE_DETECT_SEED_RATIO && ratio < RED_EYE_RATIO_LO,
            "{ratio}"
        );
        let eyes = [(260u32, 200u32), (380, 204)];
        let mut img = skin(w, h);
        for e in eyes {
            eye(&mut img, w, e, PALE, true);
        }
        let found = centres(&detect_red_eyes(&img, w, h), w, h);
        assert_eq!(found.len(), 2, "{found:?}");
        for ((fx, fy), (ex, ey)) in found.iter().zip(eyes) {
            assert!((fx - ex as f32).abs() <= 2.0 && (fy - ey as f32).abs() <= 2.0);
        }
        // One pale eye alone is not enough.
        let mut one = skin(w, h);
        eye(&mut one, w, eyes[0], PALE, true);
        assert!(detect_red_eyes(&one, w, h).is_empty());
        // Nor is a pale pair that shows no white (red specks in skin or hair).
        let mut no_white = skin(w, h);
        for e in eyes {
            eye(&mut no_white, w, e, PALE, false);
        }
        assert!(detect_red_eyes(&no_white, w, h).is_empty());
        // Nor a pair with no skin between them.
        let mut gap = img.clone();
        rect(&mut gap, w, (285, 150), (355, 260), [20, 20, 30, 255]);
        assert!(detect_red_eyes(&gap, w, h).is_empty());
    }

    /// A strong red pupil is found on its own on pale and on dark skin. On
    /// dark skin the pupil is brighter than the skin, so it needs the white
    /// of the eye; on pale skin it is a dark hole and needs nothing more.
    #[test]
    fn detect_red_eyes_finds_one_red_eye_on_pale_and_dark_skin() {
        let (w, h) = (640u32, 480u32);
        for tone in [[235u8, 200, 190, 255], [120, 80, 60, 255]] {
            let mut img = flat(w, h, tone);
            eye(&mut img, w, (300, 220), PUPIL, true);
            let found = centres(&detect_red_eyes(&img, w, h), w, h);
            assert_eq!(found.len(), 1, "{tone:?}: {found:?}");
            assert!((found[0].0 - 300.0).abs() <= 2.0 && (found[0].1 - 220.0).abs() <= 2.0);
        }
        let mut pale = flat(w, h, [235, 200, 190, 255]);
        paint(&mut pale, w, 300.0, 220.0, 5.0, PUPIL);
        assert_eq!(
            detect_red_eyes(&pale, w, h).len(),
            1,
            "bare disc in pale skin"
        );
        let mut dark = flat(w, h, [120, 80, 60, 255]);
        paint(&mut dark, w, 300.0, 220.0, 5.0, PUPIL);
        assert!(
            detect_red_eyes(&dark, w, h).is_empty(),
            "a red speck as bright as dark skin, with no white, is not an eye"
        );
        // Two of them at eye spacing are a pair of strongly red pupils.
        paint(&mut dark, w, 400.0, 224.0, 5.0, PUPIL);
        let found = centres(&detect_red_eyes(&dark, w, h), w, h);
        assert_eq!(found.len(), 2, "{found:?}");
        // A pale pair needs the white of the eye, so it is not found the same way.
        let mut pale_pair = flat(w, h, [120, 80, 60, 255]);
        for x in [300.0, 400.0] {
            paint(&mut pale_pair, w, x, 220.0, 5.0, [125, 62, 70, 255]);
        }
        assert!(detect_red_eyes(&pale_pair, w, h).is_empty());
    }

    /// Small bright red and orange lights on a dark background (fairy lights,
    /// tail lights) are never red eyes, alone, in a level row at eye spacing,
    /// or beside a lit white patch.
    #[test]
    fn detect_red_eyes_ignores_small_red_and_orange_lights_on_a_dark_background() {
        let (w, h) = (640u32, 480u32);
        let mut img = flat(w, h, [12, 10, 10, 255]);
        for (k, c) in [
            [255u8, 80, 30, 255],
            [255, 140, 40, 255],
            [230, 40, 40, 255],
        ]
        .into_iter()
        .enumerate()
        {
            let y = 120.0 + 120.0 * k as f32;
            for x in [100.0f32, 220.0, 340.0, 460.0] {
                // A dim glow round each light, then the light.
                paint(&mut img, w, x, y, 9.0, [70, 25, 12, 255]);
                paint(&mut img, w, x, y, 7.5, [140, 50, 20, 255]);
                paint(&mut img, w, x, y, 6.0, c);
            }
        }
        rect(&mut img, w, (560, 100), (600, 140), [230, 230, 225, 255]);
        paint(&mut img, w, 540.0, 120.0, 6.0, [255, 60, 30, 255]);
        assert!(
            detect_red_eyes(&img, w, h).is_empty(),
            "{:?}",
            detect_red_eyes(&img, w, h)
        );
    }

    #[test]
    fn red_eye_parity_greys_the_pupil_and_its_rim_and_leaves_skin() {
        let (w, h) = (64u32, 48u32);
        let mut img = skin(w, h);
        paint(&mut img, w, 32.0, 24.0, 8.0, [150, 95, 100, 255]); // rim, ratio about 2.4
        paint(&mut img, w, 32.0, 24.0, 5.0, PUPIL);
        let regions = [[0.2f32, 0.1, 0.6, 0.8]];
        let lin = |v: u8| srgb_to_linear(v);
        let ratio = |p: &[u8]| lin(p[0]) / lin(p[1]).max(lin(p[2]));
        // Version 1 is untouched by the parity flag.
        let mut v1 = img.clone();
        red_eye(&mut v1, w, Band::whole(h), 1.0, &regions);
        let mut v1_with = img.clone();
        red_eye_with(&mut v1_with, w, Band::whole(h), 1.0, &regions, false);
        assert_eq!(v1, v1_with);
        let mut v4 = img.clone();
        red_eye_with(&mut v4, w, Band::whole(h), 1.0, &regions, true);
        let at = |b: &[u8], x: u32, y: u32| {
            let i = ((y * w + x) * 4) as usize;
            [b[i], b[i + 1], b[i + 2], b[i + 3]]
        };
        // The strong centre goes to grey and the pale rim nearly so; version 1
        // leaves the rim as it was (its gate starts at 4).
        let p = at(&v4, 32, 24);
        assert!(
            p[0].abs_diff(p[1]) <= 1 && p[1].abs_diff(p[2]) <= 1,
            "{p:?}"
        );
        assert!(ratio(&at(&img, 32, 18)) > 2.3 && ratio(&at(&img, 32, 18)) < 2.5);
        assert!(ratio(&at(&v4, 32, 18)) < 1.2, "{:?}", at(&v4, 32, 18));
        assert_eq!(at(&v1, 32, 18), at(&img, 32, 18), "v1 rim");
        // Skin inside the region (ratio under 2) and everything outside it is
        // unchanged, and alpha is kept.
        assert_eq!(at(&v4, 32, 6), at(&img, 32, 6));
        assert_eq!(at(&v4, 2, 2), at(&img, 2, 2));
        assert!(v4
            .as_chunks::<4>()
            .0
            .iter()
            .zip(img.as_chunks::<4>().0)
            .all(|(a, b)| a[3] == b[3]));
        // Banded runs give the same bytes.
        let mut banded = img.clone();
        for (k, band) in banded.chunks_mut((w * 4 * 10) as usize).enumerate() {
            red_eye_with(
                band,
                w,
                Band {
                    top: 10 * k as u32,
                    full_height: h,
                },
                1.0,
                &regions,
                true,
            );
        }
        assert_eq!(banded, v4);
        let mut zero = img.clone();
        red_eye_with(&mut zero, w, Band::whole(h), 0.0, &regions, true);
        assert_eq!(zero, img);
    }
}
