//! Tone kernels: levels, exposure re-export, contrast, fill light, highlights, shadows, white balance, colour temperature, neutral balance and saturation.
//!
//! Every kernel validates its parameters before touching a pixel, leaves alpha
//! bit-identical, never clamps RGB (clipping happens only in
//! `LinearImage::to_srgb8`) and never produces a non-finite channel. Where an
//! intermediate product overflows, the channel saturates to `f32::MAX` with the
//! sign of the overflowed value; where an intermediate is NaN (for example
//! `0 * inf` at absurd parameters) the channel keeps its prior value.

use crate::linear::{LinearImage, LinearImageError};
use crate::ops::{self, NeutralBalance};

use super::{check_finite, finite_or_saturate};

pub use crate::linear::exposure;

/// Scene-referred middle grey, the pivot of [`contrast`].
pub const CONTRAST_PIVOT: f32 = 0.18;

/// Stops of gain that a white balance `shift` of 100 applies to red (and the
/// inverse to blue). See [`white_balance`].
pub const WHITE_BALANCE_STOPS: f32 = 0.7;

/// Keep an edited channel finite: infinities saturate to `f32::MAX` with the
/// sign of the result, NaN keeps the prior value.
fn sane(v: f32, prior: f32) -> f32 {
    if v.is_nan() {
        prior
    } else {
        finite_or_saturate(v, v)
    }
}

/// Apply a pure per-pixel RGB map, sanitising every channel. Alpha is never
/// touched.
fn map_rgb(image: &mut LinearImage, f: impl Fn([f32; 3]) -> [f32; 3]) {
    for p in image.pixels_mut() {
        let prior = [p[0], p[1], p[2]];
        let out = f(prior);
        for c in 0..3 {
            p[c] = sane(out[c], prior[c]);
        }
    }
}

/// Linear-light levels: every channel becomes `(c - black) / (white - black)`.
///
/// Difference from v1: v1 clamps the result to `[0, 1]`; v2 does not, because
/// v2 clips only at output. `(0, 1)` is an exact no-op. Non-finite `black` or
/// `white`, `black >= white`, or a non-finite span returns
/// [`LinearImageError::NonFiniteParameter`] (named `white` for the ordering
/// failure, `span` for an overflowing span) without touching any pixel.
pub fn levels(image: &mut LinearImage, black: f32, white: f32) -> Result<(), LinearImageError> {
    check_finite("black", black)?;
    check_finite("white", white)?;
    if black >= white {
        return Err(LinearImageError::NonFiniteParameter {
            name: "white",
            value: white,
        });
    }
    let span = white - black;
    check_finite("span", span)?;
    if black == 0.0 && white == 1.0 {
        return Ok(());
    }
    map_rgb(image, |rgb| rgb.map(|c| (c - black) / span));
    Ok(())
}

/// Contrast about scene-referred middle grey: `c' = (c - P) * mult + P` per
/// channel with `P =` [`CONTRAST_PIVOT`] (0.18).
///
/// Difference from v1: v1 computes `(v - 0.5) * m + 0.5` on gamma-encoded
/// bytes. This is the linear-light form. The pivot 0.18 (photographic middle
/// grey) is used rather than the decode of 0.5, which is about 0.214.
/// `mult == 1.0` is an exact no-op.
pub fn contrast(image: &mut LinearImage, mult: f32) -> Result<(), LinearImageError> {
    check_finite("mult", mult)?;
    if mult == 1.0 {
        return Ok(());
    }
    map_rgb(image, |rgb| {
        rgb.map(|c| (c - CONTRAST_PIVOT) * mult + CONTRAST_PIVOT)
    });
    Ok(())
}

/// Fill light: `Y' = Y + amount * 0.65 * sqrt(Y) * (1 - Y)` with Rec.709
/// luminance `Y`, applied by scaling the pixel (same maths as v1's
/// `ops::fill_light`).
///
/// The formula was written for `Y` in `[0, 1]`. Out-of-range decision: a pixel
/// whose luminance is outside `[0, 1]` (including a non-finite luminance) is
/// passed through unchanged, so `sqrt` never sees a negative and super-white
/// light is not pulled down. `amount == 0` is an exact no-op.
pub fn fill_light(image: &mut LinearImage, amount: f32) -> Result<(), LinearImageError> {
    check_finite("amount", amount)?;
    if amount == 0.0 {
        return Ok(());
    }
    map_rgb(image, |rgb| {
        let y = ops::luminance(rgb);
        if (0.0..=1.0).contains(&y) {
            ops::fill_light_rgb(rgb, amount)
        } else {
            rgb
        }
    });
    Ok(())
}

/// Highlights: same maths as v1's `ops::highlights` (smoothstep mask from 0.45
/// to 1.0 on Rec.709 luminance, luminance scaling).
///
/// Out-of-range decision: the mask is zero for `Y <= 0.45`, so a pixel with
/// `Y <= 1e-6` (including negative) is passed through unchanged rather than
/// collapsed to grey by the near-black path. For `Y > 1` the formula is finite
/// and is applied (the mask saturates at 1), so super-white values are brought
/// down by a positive `amount` and scaled by `1 + amount` for a negative one.
/// `amount == 0` is an exact no-op.
pub fn highlights(image: &mut LinearImage, amount: f32) -> Result<(), LinearImageError> {
    check_finite("amount", amount)?;
    if amount == 0.0 {
        return Ok(());
    }
    map_rgb(image, |rgb| {
        let y = ops::luminance(rgb);
        if y <= 1.0e-6 {
            rgb
        } else {
            ops::highlights_rgb(rgb, amount)
        }
    });
    Ok(())
}

/// Fill light with Picasa parity (render version 5; version 4 is the byte twin).
/// The maths is [`ops::fill_light_parity_rgb`], the one parity function. Zero is
/// an exact no-op; the earlier [`fill_light`] is untouched for versions 1 to 3.
pub fn fill_light_parity(image: &mut LinearImage, amount: f32) -> Result<(), LinearImageError> {
    check_finite("amount", amount)?;
    if amount == 0.0 {
        return Ok(());
    }
    map_rgb(image, |rgb| ops::fill_light_parity_rgb(rgb, amount));
    Ok(())
}

/// Highlights with Picasa parity (render version 5; version 4 is the byte twin).
/// The maths is [`ops::highlights_parity_rgb`], the one parity function.
///
/// A positive `amount` is a white-point control on the sRGB-encoded channels:
/// `e' = min(1, e / (1 - amount))`, per channel. Fitted to Picasa's `finetune2`
/// highlights output on the 1024x768 test photo: at 0.244211 the mean change per
/// channel is within one level of Picasa's. A negative `amount` darkens the
/// bright end with the earlier luminance kernel. Zero is an exact no-op. The
/// earlier [`highlights`] is untouched and stays the kernel for versions 1 to 3.
pub fn highlights_parity(image: &mut LinearImage, amount: f32) -> Result<(), LinearImageError> {
    check_finite("amount", amount)?;
    if amount == 0.0 {
        return Ok(());
    }
    map_rgb(image, |rgb| ops::highlights_parity_rgb(rgb, amount));
    Ok(())
}

/// Shadows: same maths as v1's `ops::shadows` (inverse smoothstep mask from 0
/// to 0.55 on Rec.709 luminance, luminance scaling).
///
/// Out-of-range decision: the formula is finite for every finite `Y`, and the
/// mask saturates outside `[0, 0.55]`, so it is applied as is. A pixel with
/// `Y <= 1e-6` (including negative) has no usable chroma ratio and becomes the
/// grey `Y'`, exactly as v1 does for black. `amount == 0` is an exact no-op.
pub fn shadows(image: &mut LinearImage, amount: f32) -> Result<(), LinearImageError> {
    check_finite("amount", amount)?;
    if amount == 0.0 {
        return Ok(());
    }
    map_rgb(image, |rgb| ops::shadows_rgb(rgb, amount));
    Ok(())
}

/// Shadows with Picasa parity (render version 5; version 4 is the byte twin).
/// The maths is [`ops::shadows_parity_rgb`], the one parity function.
///
/// A positive `amount` is a black-point control on the sRGB-encoded channels:
/// `e' = max(0, (e - amount) / (1 - amount))`, per channel; `amount >= 1` is
/// solid black, as in Picasa's `finetune2`. A negative `amount`
/// opens the shadows by the earlier luminance kernel at `-amount`. Zero is an
/// exact no-op. The earlier [`shadows`] is untouched and stays the kernel for
/// render versions 1 to 3.
pub fn shadows_parity(image: &mut LinearImage, amount: f32) -> Result<(), LinearImageError> {
    check_finite("amount", amount)?;
    if amount == 0.0 {
        return Ok(());
    }
    map_rgb(image, |rgb| ops::shadows_parity_rgb(rgb, amount));
    Ok(())
}

/// White balance by a von Kries gain in linear light, green anchored:
/// `R' = R * g`, `B' = B / g`, `g = 2^(WHITE_BALANCE_STOPS * shift / 100)`.
///
/// Difference from v1: v1 adds `0.3 * shift` code values to the R and B bytes
/// (additive, on gamma-encoded data, which is wrong for light). At mid grey
/// (sRGB 128) v1's +100 moves R from linear 0.216 to 0.342 (+0.66 stop) and B
/// to 0.122 (-0.82 stop); [`WHITE_BALANCE_STOPS`] = 0.7 is the matching
/// magnitude. `shift == 0` is an exact no-op. A gain that is not finite or not
/// positive (or whose inverse is not finite) returns
/// [`LinearImageError::NonFiniteParameter`] named `gain`.
pub fn white_balance(image: &mut LinearImage, shift: f32) -> Result<(), LinearImageError> {
    check_finite("shift", shift)?;
    if shift == 0.0 {
        return Ok(());
    }
    let g = 2f32.powf(WHITE_BALANCE_STOPS * shift / 100.0);
    let inv = 1.0 / g;
    if !g.is_finite() || !inv.is_finite() || g <= 0.0 {
        return Err(LinearImageError::NonFiniteParameter {
            name: "gain",
            value: g,
        });
    }
    map_rgb(image, |[r, gr, b]| [r * g, gr, b * inv]);
    Ok(())
}

/// Colour temperature by Bradford chromatic adaptation (linear RGB to XYZ to
/// Bradford LMS, per-cone gains, and back), with the same gains as v1's
/// `ops::color_temperature` (`-1` toward 10,000 K, `0` D65, `1` toward 4000 K).
/// The maths is unchanged from v1 apart from having no clamp or rounding.
/// `amount == 0` is an exact no-op.
pub fn color_temperature(image: &mut LinearImage, amount: f32) -> Result<(), LinearImageError> {
    check_finite("amount", amount)?;
    if amount == 0.0 {
        return Ok(());
    }
    let gains = ops::color_temperature_gains(amount);
    for g in gains {
        check_finite("gain", g)?;
    }
    map_rgb(image, |rgb| ops::apply_bradford_gains(rgb, gains));
    Ok(())
}

/// [`color_temperature`] with the Picasa-parity kernel (render versions 4 and 5):
/// per-channel gains (warm side and the step) or the cool-side affine map on the
/// encoded value from [`ops::color_temperature_parity_kernel`], the one parity
/// function. `amount == 0` is an exact no-op.
pub fn color_temperature_parity(
    image: &mut LinearImage,
    amount: f32,
) -> Result<(), LinearImageError> {
    check_finite("amount", amount)?;
    if amount == 0.0 {
        return Ok(());
    }
    let kernel = ops::color_temperature_parity_kernel(amount);
    for g in kernel.coefficients() {
        check_finite("gain", g)?;
    }
    map_rgb(image, |rgb| ops::color_temperature_parity_rgb(rgb, &kernel));
    Ok(())
}

/// Neutral balance: Bradford LMS gains `(l, m, s)` applied as in v1's
/// `ops::neutral_balance`. Unchanged from v1 apart from having no clamp or
/// rounding. Identity gains are an exact no-op; a non-finite gain returns
/// [`LinearImageError::NonFiniteParameter`] named `l`, `m` or `s`.
pub fn neutral_balance(
    image: &mut LinearImage,
    balance: NeutralBalance,
) -> Result<(), LinearImageError> {
    check_finite("l", balance.l)?;
    check_finite("m", balance.m)?;
    check_finite("s", balance.s)?;
    if balance.is_identity() {
        return Ok(());
    }
    let gains = ops::neutral_balance_gains(balance);
    map_rgb(image, |rgb| ops::apply_bradford_gains(rgb, gains));
    Ok(())
}

/// Neutral balance with Picasa parity (render version 5): the gains are
/// Picasa's cone gains and the colour matrix `M diag(g) A` of
/// `ops::picasa_balance_matrix` is applied to the 8-bit sRGB codes in fixed
/// point, as Picasa does (`ops::neutral_balance_parity_rgb`). Identity gains are an exact no-op; a
/// non-finite gain returns [`LinearImageError::NonFiniteParameter`] named `l`,
/// `m` or `s`. [`neutral_balance`] stays the kernel for versions 2 and 3.
pub fn neutral_balance_parity(
    image: &mut LinearImage,
    balance: NeutralBalance,
) -> Result<(), LinearImageError> {
    check_finite("l", balance.l)?;
    check_finite("m", balance.m)?;
    check_finite("s", balance.s)?;
    if balance.is_identity() {
        return Ok(());
    }
    let f = ops::picasa_balance_fixed(balance);
    map_rgb(image, |rgb| ops::neutral_balance_parity_rgb(rgb, &f));
    Ok(())
}

/// Saturation about Rec.709 luminance in linear light:
/// `c' = Y + (c - Y) * mult` per channel, unclamped.
///
/// Difference from v1: v1 uses Rec.601 luma on gamma-encoded bytes. Here
/// `Y = 0.2126 R + 0.7152 G + 0.0722 B` on linear values, so luminance is
/// preserved. `mult == 1.0` is an exact no-op.
pub fn saturation(image: &mut LinearImage, mult: f32) -> Result<(), LinearImageError> {
    check_finite("mult", mult)?;
    if mult == 1.0 {
        return Ok(());
    }
    map_rgb(image, |rgb| {
        let y = ops::luminance(rgb);
        rgb.map(|c| y + (c - y) * mult)
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALPHAS: [f32; 6] = [1.0, 0.5, 1.0, 0.25, 1.0, 1.0];

    fn test_pixels() -> Vec<[f32; 4]> {
        vec![
            [0.5, 0.25, 2.0, ALPHAS[0]],
            [0.01, 0.02, 0.005, ALPHAS[1]],
            [1.5, 0.3, 0.1, ALPHAS[2]],
            [1.0e-5, 2.0e-5, 3.0e-5, ALPHAS[3]],
            [3.0, 3.0, 3.0, ALPHAS[4]],
            [-0.1, -0.1, -0.1, ALPHAS[5]],
        ]
    }

    fn test_image() -> LinearImage {
        LinearImage::from_linear_rgba(3, 2, test_pixels()).unwrap()
    }

    fn y64(c: [f64; 3]) -> f64 {
        0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
    }

    fn close(actual: f32, expected: f64) -> bool {
        (actual as f64 - expected).abs() <= 1.0e-5 * expected.abs() + 1.0e-6
    }

    /// Compare every output pixel with `f` applied to the original in f64, and
    /// require alpha to be bit-identical and every channel finite.
    fn assert_matches(after: &LinearImage, f: impl Fn([f64; 3]) -> [f64; 3]) {
        for (i, (a, o)) in after.pixels().iter().zip(test_pixels()).enumerate() {
            let e = f([o[0] as f64, o[1] as f64, o[2] as f64]);
            for c in 0..3 {
                assert!(a[c].is_finite());
                assert!(
                    close(a[c], e[c]),
                    "pixel {i} channel {c}: got {} expected {}",
                    a[c],
                    e[c]
                );
            }
            assert_eq!(a[3].to_bits(), o[3].to_bits(), "alpha pixel {i}");
        }
    }

    fn bits(img: &LinearImage) -> Vec<[u32; 4]> {
        img.pixels().iter().map(|p| p.map(f32::to_bits)).collect()
    }

    fn smooth64(e0: f64, e1: f64, v: f64) -> f64 {
        let t = ((v - e0) / (e1 - e0)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    fn scale64(c: [f64; 3], old: f64, new: f64) -> [f64; 3] {
        if old <= 1.0e-6 {
            [new; 3]
        } else {
            c.map(|v| v * new / old)
        }
    }

    fn mul(m: [[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
        [
            m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
            m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
            m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
        ]
    }

    fn bradford64(c: [f64; 3], gains: [f64; 3]) -> [f64; 3] {
        let to_xyz = [
            [0.4124564, 0.3575761, 0.1804375],
            [0.2126729, 0.7151522, 0.072175],
            [0.0193339, 0.119192, 0.9503041],
        ];
        let from_xyz = [
            [3.2404542, -1.5371385, -0.4985314],
            [-0.969266, 1.8760108, 0.041556],
            [0.0556434, -0.2040259, 1.0572252],
        ];
        let brad = [
            [0.8951, 0.2664, -0.1614],
            [-0.7502, 1.7135, 0.0367],
            [0.0389, -0.0685, 1.0296],
        ];
        let brad_inv = [
            [0.9869929, -0.1470543, 0.1599627],
            [0.4323053, 0.5183603, 0.0492912],
            [-0.0085287, 0.0400428, 0.9684867],
        ];
        let mut lms = mul(brad, mul(to_xyz, c));
        for i in 0..3 {
            lms[i] *= gains[i];
        }
        mul(from_xyz, mul(brad_inv, lms))
    }

    #[test]
    fn levels_matches_arithmetic() {
        let mut img = test_image();
        levels(&mut img, 0.05, 0.8).unwrap();
        let (b, w) = (0.05f32 as f64, 0.8f32 as f64);
        assert_matches(&img, |c| c.map(|v| (v - b) / (w - b)));
        // Not clamped: the 3.0 pixel exceeds 1 and the -0.1 pixel is below 0.
        assert!(img.pixels()[4][0] > 1.0);
        assert!(img.pixels()[5][0] < 0.0);
    }

    #[test]
    fn contrast_matches_arithmetic_and_direction() {
        let mut img = test_image();
        contrast(&mut img, 1.5).unwrap();
        assert_matches(&img, |c| {
            c.map(|v| (v - 0.18f32 as f64) * 1.5 + 0.18f32 as f64)
        });

        let mut g = LinearImage::from_linear_rgba(
            2,
            1,
            vec![[0.5, 0.5, 0.5, 1.0], [0.05, 0.05, 0.05, 1.0]],
        )
        .unwrap();
        contrast(&mut g, 2.0).unwrap();
        assert!(g.pixels()[0][0] > 0.5);
        assert!(g.pixels()[1][0] < 0.05);
    }

    #[test]
    fn fill_light_matches_arithmetic() {
        let mut img = test_image();
        fill_light(&mut img, 0.5).unwrap();
        assert_matches(&img, |c| {
            let y = y64(c);
            if !(0.0..=1.0).contains(&y) {
                return c;
            }
            let t = y + 0.5 * 0.65 * y.sqrt() * (1.0 - y);
            scale64(c, y, t)
        });
        // Out-of-range luminance passes through.
        assert_eq!(img.pixels()[4][..3], [3.0, 3.0, 3.0]);
        assert_eq!(img.pixels()[5][..3], [-0.1, -0.1, -0.1]);
    }

    #[test]
    fn highlights_matches_arithmetic() {
        for amount in [0.5f32, -0.5] {
            let mut img = test_image();
            highlights(&mut img, amount).unwrap();
            let a = amount as f64;
            assert_matches(&img, |c| {
                let y = y64(c);
                if y <= 1.0e-6 {
                    return c;
                }
                let m = smooth64(0.45, 1.0, y);
                let t = if a > 0.0 {
                    y + a * m * (1.0 - y)
                } else {
                    y * (1.0 + a * m)
                };
                scale64(c, y, t)
            });
        }
    }

    #[test]
    fn shadows_matches_arithmetic() {
        for amount in [0.5f32, -0.5] {
            let mut img = test_image();
            shadows(&mut img, amount).unwrap();
            let a = amount as f64;
            assert_matches(&img, |c| {
                let y = y64(c);
                let m = 1.0 - smooth64(0.0, 0.55, y);
                let t = if a > 0.0 {
                    y + a * m * (0.55 - y).max(0.0)
                } else {
                    y * (1.0 + a * m)
                };
                scale64(c, y, t)
            });
        }
    }

    #[test]
    fn white_balance_matches_arithmetic_and_ratio() {
        let mut img = test_image();
        white_balance(&mut img, 50.0).unwrap();
        let g = 2f64.powf(0.35);
        assert_matches(&img, |c| [c[0] * g, c[1], c[2] / g]);

        let mut grey = LinearImage::from_linear_rgba(1, 1, vec![[0.25, 0.25, 0.25, 1.0]]).unwrap();
        white_balance(&mut grey, 50.0).unwrap();
        let p = grey.pixels()[0];
        let ratio = (p[0] / p[1]) as f64;
        assert!((ratio - g).abs() <= 1.0e-6 * g, "ratio {ratio}");
        assert!(p[2] < p[1]);
    }

    #[test]
    fn color_temperature_matches_arithmetic() {
        // Gains restated from the Kim et al. cubic spline for the CCT locus.
        let gains_for = |amount: f64| {
            let k = if amount > 0.0 {
                6504.0 - amount * 2504.0
            } else {
                6504.0 - amount * 3496.0
            };
            let x = if k <= 4000.0 {
                -0.2661239e9 / k.powi(3) - 0.234358e6 / k.powi(2) + 0.8776956e3 / k + 0.17991
            } else {
                -3.0258469e9 / k.powi(3) + 2.1070379e6 / k.powi(2) + 0.2226347e3 / k + 0.24039
            };
            let y = if k <= 2222.0 {
                -1.1063814 * x.powi(3) - 1.3481102 * x.powi(2) + 2.18555832 * x - 0.20219683
            } else if k <= 4000.0 {
                -0.9549476 * x.powi(3) - 1.37418593 * x.powi(2) + 2.09137015 * x - 0.16748867
            } else {
                3.081758 * x.powi(3) - 5.8733867 * x.powi(2) + 3.75112997 * x - 0.37001483
            };
            let target = [x / y, 1.0, (1.0 - x - y) / y];
            let brad = [
                [0.8951, 0.2664, -0.1614],
                [-0.7502, 1.7135, 0.0367],
                [0.0389, -0.0685, 1.0296],
            ];
            let s = mul(brad, [0.95047, 1.0, 1.08883]);
            let t = mul(brad, target);
            [t[0] / s[0], t[1] / s[1], t[2] / s[2]]
        };
        for amount in [0.5f32, -0.5] {
            let mut img = test_image();
            color_temperature(&mut img, amount).unwrap();
            let gains = gains_for(amount as f64);
            assert_matches(&img, |c| bradford64(c, gains));
        }
    }

    #[test]
    fn neutral_balance_matches_arithmetic() {
        let mut img = test_image();
        let b = NeutralBalance {
            l: 1.2,
            m: 1.0,
            s: 0.8,
        };
        neutral_balance(&mut img, b).unwrap();
        let gains = [1.2f32 as f64, 1.0, 0.8f32 as f64];
        assert_matches(&img, |c| bradford64(c, gains));
    }

    #[test]
    fn saturation_matches_arithmetic() {
        for mult in [1.5f32, 0.0] {
            let mut img = test_image();
            saturation(&mut img, mult).unwrap();
            let m = mult as f64;
            assert_matches(&img, |c| {
                let y = y64(c);
                c.map(|v| y + (v - y) * m)
            });
        }
    }

    #[test]
    fn identity_parameters_are_bit_identical() {
        let before = bits(&test_image());
        let mut img = test_image();
        levels(&mut img, 0.0, 1.0).unwrap();
        contrast(&mut img, 1.0).unwrap();
        fill_light(&mut img, 0.0).unwrap();
        highlights(&mut img, 0.0).unwrap();
        shadows(&mut img, 0.0).unwrap();
        white_balance(&mut img, 0.0).unwrap();
        color_temperature(&mut img, 0.0).unwrap();
        neutral_balance(&mut img, NeutralBalance::IDENTITY).unwrap();
        saturation(&mut img, 1.0).unwrap();
        exposure(&mut img, 0.0).unwrap();
        assert_eq!(bits(&img), before);
    }

    #[test]
    fn extreme_inputs_stay_finite_with_alpha_intact() {
        let pixels = vec![
            [1.0e30, -1.0, 3.0e38, 1.0],
            [-3.0e38, 3.0e38, -3.0e38, 0.5],
            [0.0, 0.0, 0.0, 0.0],
            [1.0e-30, -1.0e-30, 1.0e30, 0.75],
        ];
        let alphas: Vec<u32> = pixels.iter().map(|p: &[f32; 4]| p[3].to_bits()).collect();
        type Op = Box<dyn Fn(&mut LinearImage) -> Result<(), LinearImageError>>;
        let ops_list: Vec<Op> = vec![
            Box::new(|i| levels(i, -1.0e30, 1.0e-3)),
            Box::new(|i| levels(i, 0.3, 0.3001)),
            Box::new(|i| contrast(i, 1.0e30)),
            Box::new(|i| contrast(i, -1.0e30)),
            Box::new(|i| fill_light(i, 1.0e30)),
            Box::new(|i| fill_light(i, -1.0e38)),
            Box::new(|i| highlights(i, 1.0e30)),
            Box::new(|i| highlights(i, -1.0e38)),
            Box::new(|i| shadows(i, 1.0e30)),
            Box::new(|i| shadows(i, -1.0e38)),
            Box::new(|i| white_balance(i, 1000.0)),
            Box::new(|i| white_balance(i, -1000.0)),
            Box::new(|i| color_temperature(i, 1.0)),
            Box::new(|i| color_temperature(i, -1.0)),
            Box::new(|i| {
                neutral_balance(
                    i,
                    NeutralBalance {
                        l: 4.0,
                        m: 0.25,
                        s: 1.0e30,
                    },
                )
            }),
            Box::new(|i| saturation(i, 1.0e30)),
            Box::new(|i| saturation(i, -1.0e30)),
        ];
        for (n, op) in ops_list.iter().enumerate() {
            let mut img = LinearImage::from_linear_rgba(2, 2, pixels.clone()).unwrap();
            let _ = op(&mut img);
            for (p, a) in img.pixels().iter().zip(&alphas) {
                assert!(p[..3].iter().all(|c| c.is_finite()), "op {n}: {p:?}");
                assert_eq!(p[3].to_bits(), *a, "op {n} alpha");
            }
        }
    }

    #[test]
    fn non_finite_parameters_error_and_leave_pixels_untouched() {
        let before = bits(&test_image());
        let bad = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY];
        for v in bad {
            let nb = NeutralBalance {
                l: v,
                m: 1.0,
                s: 1.0,
            };
            let mut img = test_image();
            let results = [
                levels(&mut img, v, 1.0),
                levels(&mut img, 0.0, v),
                contrast(&mut img, v),
                fill_light(&mut img, v),
                highlights(&mut img, v),
                shadows(&mut img, v),
                white_balance(&mut img, v),
                color_temperature(&mut img, v),
                neutral_balance(&mut img, nb),
                saturation(&mut img, v),
            ];
            for (n, r) in results.iter().enumerate() {
                assert!(r.is_err(), "kernel {n} accepted {v}");
            }
            assert_eq!(bits(&img), before);
        }
        let mut img = test_image();
        assert!(levels(&mut img, 0.5, 0.5).is_err());
        assert!(levels(&mut img, 0.9, 0.1).is_err());
        assert!(white_balance(&mut img, 1.0e6).is_err());
        assert_eq!(bits(&img), before);
    }

    /// 16x16 RGBA8 with varied colour, a black pixel and varied alpha.
    fn pattern() -> Vec<u8> {
        let mut v = Vec::with_capacity(16 * 16 * 4);
        for y in 0..16u32 {
            for x in 0..16u32 {
                v.push((x * 17) as u8);
                v.push((y * 16 + x * 3) as u8);
                v.push(((x * 31 + y * 53) % 256) as u8);
                v.push((255 - (x + y) * 8) as u8);
            }
        }
        v
    }

    fn cross_check(
        v1: impl Fn(&mut [u8]),
        v2: impl Fn(&mut LinearImage) -> Result<(), LinearImageError>,
    ) {
        let src = pattern();
        let mut bytes = src.clone();
        v1(&mut bytes);
        let mut img = LinearImage::from_srgb8(16, 16, &src).unwrap();
        v2(&mut img).unwrap();
        let out = img.to_srgb8();
        for (i, (a, b)) in bytes.iter().zip(&out).enumerate() {
            assert!(
                (*a as i32 - *b as i32).abs() <= 1,
                "byte {i}: v1 {a} v2 {b}"
            );
        }
    }

    #[test]
    fn unchanged_maths_agrees_with_v1_bytes_within_one() {
        cross_check(|b| ops::levels(b, 0.1, 0.9), |i| levels(i, 0.1, 0.9));
        cross_check(|b| ops::fill_light(b, 0.6), |i| fill_light(i, 0.6));
        for a in [0.7f32, -0.7] {
            cross_check(|b| ops::highlights(b, a), |i| highlights(i, a));
            cross_check(|b| ops::shadows(b, a), |i| shadows(i, a));
        }
        for a in [0.6f32, -0.6] {
            cross_check(
                |b| ops::color_temperature(b, a),
                |i| color_temperature(i, a),
            );
        }
        let nb = NeutralBalance {
            l: 1.2,
            m: 0.9,
            s: 0.8,
        };
        cross_check(|b| ops::neutral_balance(b, nb), |i| neutral_balance(i, nb));
    }

    #[test]
    fn neutral_balance_parity_float_agrees_with_the_byte_kernel() {
        // The float kernel quantises to the 8-bit codes Picasa works on, so it
        // is the byte kernel exactly (render versions 4 and 5 agree).
        for nb in [
            NeutralBalance {
                l: 0.9622,
                m: 0.999,
                s: 1.0668,
            },
            NeutralBalance {
                l: 1.0887,
                m: 0.9867,
                s: 0.8721,
            },
        ] {
            cross_check(
                |b| ops::neutral_balance_with(b, nb, true),
                |i| neutral_balance_parity(i, nb),
            );
        }
        let mut img = LinearImage::from_srgb8(16, 16, &pattern()).unwrap();
        let before = img.to_srgb8();
        neutral_balance_parity(&mut img, NeutralBalance::IDENTITY).unwrap();
        assert_eq!(img.to_srgb8(), before);
        let bad = NeutralBalance {
            l: f32::NAN,
            m: 1.0,
            s: 1.0,
        };
        assert!(neutral_balance_parity(&mut img, bad).is_err());
    }
}
