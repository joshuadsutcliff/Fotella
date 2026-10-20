//! Pure RGBA8 image operations used by the non-destructive edit renderer.
//!
//! Tone and colour calculations decode sRGB to linear-light sRGB before doing
//! their maths, then encode back to sRGB. Colour temperature and neutral
//! balance convert linear sRGB through CIE XYZ and Bradford LMS. Alpha is
//! always copied unchanged. Every neutral parameter has an explicit early
//! return, which makes a neutral operation byte-exact rather than relying on a
//! floating-point round trip to happen to reproduce the input.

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

/// Lift shadows and midtones while progressively protecting highlights.
/// `amount` is expected in `[0, 1]`; zero is an exact no-op.
pub fn fill_light(buf: &mut [u8], amount: f32) {
    if amount == 0.0 {
        return;
    }
    map_linear_rgb(buf, |rgb| {
        let y = luminance(rgb);
        let target = y + amount * 0.65 * y.sqrt() * (1.0 - y);
        scale_luminance(rgb, y, target)
    });
}

/// Adjust the bright end. `amount` is expected in `[-1, 1]`; positive values
/// raise highlights and negative values lower them. Zero is an exact no-op.
pub fn highlights(buf: &mut [u8], amount: f32) {
    if amount == 0.0 {
        return;
    }
    map_linear_rgb(buf, |rgb| {
        let y = luminance(rgb);
        let mask = smoothstep(0.45, 1.0, y);
        let target = if amount > 0.0 {
            y + amount * mask * (1.0 - y)
        } else {
            y * (1.0 + amount * mask)
        };
        scale_luminance(rgb, y, target)
    });
}

/// Adjust the dark end. `amount` is expected in `[-1, 1]`; positive values
/// open shadows and negative values deepen them. Zero is an exact no-op.
pub fn shadows(buf: &mut [u8], amount: f32) {
    if amount == 0.0 {
        return;
    }
    map_linear_rgb(buf, |rgb| {
        let y = luminance(rgb);
        let mask = 1.0 - smoothstep(0.0, 0.55, y);
        let target = if amount > 0.0 {
            y + amount * mask * (0.55 - y).max(0.0)
        } else {
            y * (1.0 + amount * mask)
        };
        scale_luminance(rgb, y, target)
    });
}

/// Shift colour temperature using Bradford chromatic adaptation in CIE XYZ.
/// `amount` is expected in `[-1, 1]`; `-1` maps D65 toward 10,000 K, `0` is
/// D65 (6504 K), and `1` maps toward 4000 K. Zero is an exact no-op.
pub fn color_temperature(buf: &mut [u8], amount: f32) {
    if amount == 0.0 {
        return;
    }
    let kelvin = if amount > 0.0 {
        6504.0 - amount * 2504.0
    } else {
        6504.0 + (-amount) * 3496.0
    };
    let gains = adaptation_gains(D65_XYZ, cct_white_xyz(kelvin as f64));
    map_linear_rgb(buf, |rgb| apply_bradford_gains(rgb, gains));
}

/// Compute Bradford LMS gains that make an sRGB sample neutral at the same
/// CIE Y luminance. This is pure and does not require an image, so a picker UI
/// can call it immediately after sampling one pixel. Gains are clamped to
/// `[0.25, 4.0]`; a black or already-neutral sample returns the identity.
pub fn neutral_balance_from_sample(sample: [u8; 3]) -> NeutralBalance {
    if sample[0] == sample[1] && sample[1] == sample[2] {
        return NeutralBalance::IDENTITY;
    }
    let rgb = [
        srgb_to_linear(sample[0]),
        srgb_to_linear(sample[1]),
        srgb_to_linear(sample[2]),
    ];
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
/// no-op.
pub fn neutral_balance(buf: &mut [u8], balance: NeutralBalance) {
    if balance.is_identity() {
        return;
    }
    let gains = [balance.l, balance.m, balance.s];
    map_linear_rgb(buf, |rgb| apply_bradford_gains(rgb, gains));
}

/// Apply a radius-1 Gaussian unsharp mask. `amount` is expected in `[0, 2]`;
/// zero is an exact no-op. The 3x3 separable `[1, 2, 1] / 4` blur keeps the
/// kernel small enough for interactive CPU previews while catching one-pixel
/// edge softness typical of a display-sized photo.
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
/// cream-white endpoints.
pub fn sepia(buf: &mut [u8], amount: f32) {
    if amount == 0.0 {
        return;
    }
    const SHADOW: [f32; 3] = [0.035, 0.012, 0.004];
    const HIGHLIGHT: [f32; 3] = [1.0, 0.78, 0.48];
    map_linear_rgb(buf, |rgb| {
        let y = luminance(rgb);
        let duo = lerp3(SHADOW, HIGHLIGHT, y);
        lerp3(rgb, duo, amount)
    });
}

/// User-colour duotone. The selected sRGB colour supplies the shadow endpoint
/// at 8 percent intensity and white supplies the highlight endpoint. `amount`
/// is expected in `[0, 1]`; zero is an exact no-op.
pub fn tint(buf: &mut [u8], color: [u8; 3], amount: f32) {
    if amount == 0.0 {
        return;
    }
    let picked = [
        srgb_to_linear(color[0]),
        srgb_to_linear(color[1]),
        srgb_to_linear(color[2]),
    ];
    let shadow = [picked[0] * 0.08, picked[1] * 0.08, picked[2] * 0.08];
    map_linear_rgb(buf, |rgb| {
        let duo = lerp3(shadow, [1.0; 3], luminance(rgb));
        lerp3(rgb, duo, amount)
    });
}

/// Add deterministic monochrome film grain. `amount` is expected in `[0, 1]`;
/// zero is an exact no-op. A photo fingerprint and pixel index are mixed with
/// `seed` through SplitMix64, so repeated preview and export renders of the
/// same operation and pixels produce identical bytes without hidden state.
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

fn srgb_to_linear(v: u8) -> f32 {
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

fn luminance(rgb: [f32; 3]) -> f32 {
    0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]
}

fn scale_luminance(rgb: [f32; 3], old: f32, new: f32) -> [f32; 3] {
    if old <= 1.0e-6 {
        [new; 3]
    } else {
        let scale = new / old;
        [rgb[0] * scale, rgb[1] * scale, rgb[2] * scale]
    }
}

fn smoothstep(edge0: f32, edge1: f32, value: f32) -> f32 {
    let t = ((value - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

const RGB_TO_XYZ: [[f32; 3]; 3] = [
    [0.412_456_4, 0.357_576_1, 0.180_437_5],
    [0.212_672_9, 0.715_152_2, 0.072_175],
    [0.019_333_9, 0.119_192, 0.950_304_1],
];
const XYZ_TO_RGB: [[f32; 3]; 3] = [
    [3.240_454_2, -1.537_138_5, -0.498_531_4],
    [-0.969_266, 1.876_010_8, 0.041_556],
    [0.055_643_4, -0.204_025_9, 1.057_225_2],
];
const BRADFORD: [[f32; 3]; 3] = [
    [0.8951, 0.2664, -0.1614],
    [-0.7502, 1.7135, 0.0367],
    [0.0389, -0.0685, 1.0296],
];
const BRADFORD_INV: [[f32; 3]; 3] = [
    [0.986_992_9, -0.147_054_3, 0.159_962_7],
    [0.432_305_3, 0.518_360_3, 0.049_291_2],
    [-0.008_528_7, 0.040_042_8, 0.968_486_7],
];
const D65_XYZ: [f32; 3] = [0.95047, 1.0, 1.08883];

fn mul3(matrix: [[f32; 3]; 3], vector: [f32; 3]) -> [f32; 3] {
    [
        matrix[0][0] * vector[0] + matrix[0][1] * vector[1] + matrix[0][2] * vector[2],
        matrix[1][0] * vector[0] + matrix[1][1] * vector[1] + matrix[1][2] * vector[2],
        matrix[2][0] * vector[0] + matrix[2][1] * vector[1] + matrix[2][2] * vector[2],
    ]
}

fn adaptation_gains(source_xyz: [f32; 3], target_xyz: [f32; 3]) -> [f32; 3] {
    let source = mul3(BRADFORD, source_xyz);
    let target = mul3(BRADFORD, target_xyz);
    [
        target[0] / source[0],
        target[1] / source[1],
        target[2] / source[2],
    ]
}

fn apply_bradford_gains(rgb: [f32; 3], gains: [f32; 3]) -> [f32; 3] {
    let xyz = mul3(RGB_TO_XYZ, rgb);
    let mut lms = mul3(BRADFORD, xyz);
    for c in 0..3 {
        lms[c] *= gains[c];
    }
    mul3(XYZ_TO_RGB, mul3(BRADFORD_INV, lms))
}

fn cct_white_xyz(kelvin: f64) -> [f32; 3] {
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

fn splitmix64(mut value: u64) -> u64 {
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
}
