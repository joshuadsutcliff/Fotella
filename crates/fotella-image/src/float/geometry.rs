//! Geometry kernels: rotate, crop and straighten. These return a new image.
//!
//! The index mapping, the straighten canvas size, the sampling grid and the
//! source-boundary rule are exactly render version 1's, so the edit crate's
//! `FrameMap` stays valid for both versions. The one difference is colour
//! handling: straighten interpolates premultiplied linear RGB and alpha, then
//! divides by alpha, so a partly transparent fringe keeps its true colour.
//! Nothing is rounded or clamped.

use crate::linear::{LinearImage, LinearImageError};

/// A clockwise quarter turn. The identity is not a variant; callers skip the
/// kernel for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuarterTurn {
    /// 90 degrees clockwise. Swaps width and height.
    Cw90,
    /// 180 degrees. Keeps the size.
    Cw180,
    /// 270 degrees clockwise. Swaps width and height.
    Cw270,
}

/// Turn the image by a fixed quarter turn, with render version 1's index
/// mapping: Cw90 is `dst(x', y') = src(y', h-1-x')`, Cw180 is
/// `dst(x, y) = src(w-1-x, h-1-y)` and Cw270 is `dst(x', y') = src(w-1-y', x')`.
pub fn rotate(image: &LinearImage, turn: QuarterTurn) -> LinearImage {
    let (w, h) = (image.width() as usize, image.height() as usize);
    let src = image.pixels();
    let (nw, nh) = match turn {
        QuarterTurn::Cw180 => (w, h),
        QuarterTurn::Cw90 | QuarterTurn::Cw270 => (h, w),
    };
    let mut dst = Vec::with_capacity(src.len());
    for y in 0..nh {
        for x in 0..nw {
            let (sx, sy) = match turn {
                QuarterTurn::Cw90 => (y, h - 1 - x),
                QuarterTurn::Cw180 => (w - 1 - x, h - 1 - y),
                QuarterTurn::Cw270 => (w - 1 - y, x),
            };
            dst.push(src[sy * w + sx]);
        }
    }
    LinearImage::from_parts_unchecked(nw as u32, nh as u32, dst)
}

/// Mirror the image: `h` swaps left and right (`dst(x, y) = src(w-1-x, y)`),
/// `v` swaps top and bottom (`dst(x, y) = src(x, h-1-y)`). The size is kept and
/// no pixel value changes.
pub fn flip(image: &LinearImage, h: bool, v: bool) -> LinearImage {
    let (w, ht) = (image.width() as usize, image.height() as usize);
    let src = image.pixels();
    let mut dst = Vec::with_capacity(src.len());
    for y in 0..ht {
        let sy = if v { ht - 1 - y } else { y };
        for x in 0..w {
            let sx = if h { w - 1 - x } else { x };
            dst.push(src[sy * w + sx]);
        }
    }
    LinearImage::from_parts_unchecked(w as u32, ht as u32, dst)
}

/// Keep the `w` by `h` window whose top-left pixel is `(x0, y0)`. The caller
/// computes the bounds (render version 1's `crop_bounds`). A zero size or a
/// window that leaves the image is rejected with
/// [`LinearImageError::ZeroDimension`] or
/// [`LinearImageError::DimensionMismatch`].
pub fn crop(
    image: &LinearImage,
    x0: u32,
    y0: u32,
    w: u32,
    h: u32,
) -> Result<LinearImage, LinearImageError> {
    if w == 0 || h == 0 {
        return Err(LinearImageError::ZeroDimension {
            width: w,
            height: h,
        });
    }
    let (iw, ih) = (image.width() as u64, image.height() as u64);
    if x0 as u64 + w as u64 > iw || y0 as u64 + h as u64 > ih {
        return Err(LinearImageError::DimensionMismatch {
            width: w,
            height: h,
            expected: (iw as usize) * (ih as usize),
            actual: (x0 as usize)
                .saturating_add(w as usize)
                .saturating_mul((y0 as usize).saturating_add(h as usize)),
        });
    }
    let (iw, x0, y0, w, h) = (
        iw as usize,
        x0 as usize,
        y0 as usize,
        w as usize,
        h as usize,
    );
    let src = image.pixels();
    let mut dst = Vec::with_capacity(w * h);
    for y in 0..h {
        let row = (y0 + y) * iw + x0;
        dst.extend_from_slice(&src[row..row + w]);
    }
    Ok(LinearImage::from_parts_unchecked(w as u32, h as u32, dst))
}

/// The canvas [`straighten`] grows a `w` by `h` image to for `deg` degrees:
/// the rotated bounding box, rounded up, at least one pixel each way.
pub fn straighten_size(w: u32, h: u32, deg: f32) -> (u32, u32) {
    let theta = (deg as f64).to_radians();
    let (sin, cos) = theta.sin_cos();
    let (wf, hf) = (w as f64, h as f64);
    let nw = (wf * cos.abs() + hf * sin.abs()).ceil().max(1.0) as u32;
    let nh = (wf * sin.abs() + hf * cos.abs()).ceil().max(1.0) as u32;
    (nw, nh)
}

/// The zoom the parity straighten applies to a `w` by `h` image at `deg`
/// degrees: the smallest scale at which the rotated source still covers every
/// destination pixel centre, the maximum over the four corners. Measured on the
/// box of pixel centres (`w - 1` by `h - 1`), so bilinear sampling never leaves
/// the source. One for a frame under two pixels each way.
pub fn straighten_zoom(w: u32, h: u32, deg: f32) -> f64 {
    let (a, b) = ((w as f64 - 1.0) / 2.0, (h as f64 - 1.0) / 2.0);
    if a <= 0.0 || b <= 0.0 {
        return 1.0;
    }
    let (sin, cos) = (deg as f64).to_radians().sin_cos();
    let zx = (a * cos.abs() + b * sin.abs()) / a;
    let zy = (a * sin.abs() + b * cos.abs()) / b;
    zx.max(zy).max(1.0)
}

/// The canvas of a straighten: [`straighten_size`] for the bounding-box
/// behaviour, the input size for the parity behaviour (which zooms to fill).
pub fn straighten_size_with(w: u32, h: u32, deg: f32, parity: bool) -> (u32, u32) {
    if parity {
        (w, h)
    } else {
        straighten_size(w, h, deg)
    }
}

/// Rotate about the centre by `deg` degrees and grow the canvas to
/// [`straighten_size`], sampling bilinearly and leaving exposed corners
/// transparent `[0, 0, 0, 0]`.
///
/// Each destination pixel centre is rotated back by `-theta`; a source
/// coordinate outside `0..=w-1` by `0..=h-1` is transparent (render version
/// 1's rule). Interpolation runs on premultiplied linear RGB and alpha in f64;
/// the result is divided by the interpolated alpha, and where that is zero the
/// pixel is `[0, 0, 0, 0]`. Interpolated alpha is capped at `1.0` only to
/// absorb rounding. Zero degrees returns a clone; a non-finite angle is
/// [`LinearImageError::NonFiniteParameter`].
pub fn straighten(image: &LinearImage, deg: f32) -> Result<LinearImage, LinearImageError> {
    straighten_with(image, deg, false)
}

/// [`straighten`], or with `parity` the Picasa behaviour: the canvas keeps the
/// input size and the rotated source is scaled up by [`straighten_zoom`] about
/// the centre so it fills the frame. No corner is exposed; the sampler clamps
/// to the edge pixels to absorb rounding.
pub fn straighten_with(
    image: &LinearImage,
    deg: f32,
    parity: bool,
) -> Result<LinearImage, LinearImageError> {
    if !deg.is_finite() {
        return Err(LinearImageError::NonFiniteParameter {
            name: "deg",
            value: deg,
        });
    }
    if deg == 0.0 {
        return Ok(image.clone());
    }
    let theta = (deg as f64).to_radians();
    let (sin, cos) = theta.sin_cos();
    let (w, h) = (image.width(), image.height());
    let (nw, nh) = straighten_size_with(w, h, deg, parity);
    let zoom = if parity {
        straighten_zoom(w, h, deg)
    } else {
        1.0
    };
    let (wu, hu) = (w as usize, h as usize);
    let src = image.pixels();
    let (src_cx, src_cy) = (w as f64 / 2.0, h as f64 / 2.0);
    let (dst_cx, dst_cy) = (nw as f64 / 2.0, nh as f64 / 2.0);

    let at = |x: usize, y: usize| {
        let p = src[y * wu + x];
        let a = p[3] as f64;
        [p[0] as f64 * a, p[1] as f64 * a, p[2] as f64 * a, a]
    };
    let sample = |fx: f64, fy: f64| -> [f32; 4] {
        let (fx, fy) = if parity {
            (
                fx.clamp(0.0, (wu - 1) as f64),
                fy.clamp(0.0, (hu - 1) as f64),
            )
        } else {
            (fx, fy)
        };
        if fx < 0.0 || fy < 0.0 || fx > (wu - 1) as f64 || fy > (hu - 1) as f64 {
            return [0.0; 4];
        }
        let x0 = fx.floor() as usize;
        let y0 = fy.floor() as usize;
        let x1 = (x0 + 1).min(wu - 1);
        let y1 = (y0 + 1).min(hu - 1);
        let dx = fx - x0 as f64;
        let dy = fy - y0 as f64;
        let (p00, p10, p01, p11) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
        let mut m = [0.0f64; 4];
        for c in 0..4 {
            let top = p00[c] * (1.0 - dx) + p10[c] * dx;
            let bot = p01[c] * (1.0 - dx) + p11[c] * dx;
            m[c] = top * (1.0 - dy) + bot * dy;
        }
        if m[3] <= 0.0 {
            return [0.0; 4];
        }
        [
            (m[0] / m[3]) as f32,
            (m[1] / m[3]) as f32,
            (m[2] / m[3]) as f32,
            m[3].min(1.0) as f32,
        ]
    };

    let mut dst = Vec::with_capacity(nw as usize * nh as usize);
    for y in 0..nh as usize {
        for x in 0..nw as usize {
            let rx = x as f64 + 0.5 - dst_cx;
            let ry = y as f64 + 0.5 - dst_cy;
            let sx = (rx * cos + ry * sin) / zoom + src_cx - 0.5;
            let sy = (-rx * sin + ry * cos) / zoom + src_cy - 0.5;
            dst.push(sample(sx, sy));
        }
    }
    Ok(LinearImage::from_parts_unchecked(nw, nh, dst))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 3x2 image with six distinct pixels: red channel is 0.1..0.6 in
    /// row-major order.
    fn six() -> LinearImage {
        let px: Vec<[f32; 4]> = (0..6)
            .map(|i| [0.1 * (i + 1) as f32, 0.0, 0.0, 1.0])
            .collect();
        LinearImage::from_linear_rgba(3, 2, px).unwrap()
    }

    fn reds(img: &LinearImage) -> Vec<f32> {
        img.pixels().iter().map(|p| p[0]).collect()
    }

    // Source layout (index = red*10):   1 2 3
    //                                   4 5 6
    #[test]
    fn rotate_cw90_positions() {
        let out = rotate(&six(), QuarterTurn::Cw90);
        assert_eq!((out.width(), out.height()), (2, 3));
        // Clockwise 90: rows read bottom-to-top as columns:
        //   4 1
        //   5 2
        //   6 3
        assert_eq!(reds(&out), vec![0.4, 0.1, 0.5, 0.2, 0.6, 0.3]);
    }

    #[test]
    fn rotate_cw180_positions() {
        let out = rotate(&six(), QuarterTurn::Cw180);
        assert_eq!((out.width(), out.height()), (3, 2));
        assert_eq!(reds(&out), vec![0.6, 0.5, 0.4, 0.3, 0.2, 0.1]);
    }

    #[test]
    fn rotate_cw270_positions() {
        let out = rotate(&six(), QuarterTurn::Cw270);
        assert_eq!((out.width(), out.height()), (2, 3));
        //   3 6
        //   2 5
        //   1 4
        assert_eq!(reds(&out), vec![0.3, 0.6, 0.2, 0.5, 0.1, 0.4]);
    }

    #[test]
    fn four_quarter_turns_are_identity() {
        let img = six();
        let mut cur = img.clone();
        for _ in 0..4 {
            cur = rotate(&cur, QuarterTurn::Cw90);
        }
        assert_eq!(cur, img);
    }

    #[test]
    fn rotate_keeps_alpha_and_matches_v1_bytes() {
        // v1 mapping restated: Cw90 dst(x',y') = src(y', h-1-x'),
        // Cw180 dst(x,y) = src(w-1-x, h-1-y), Cw270 dst(x',y') = src(w-1-y', x').
        let (w, h) = (3usize, 2usize);
        let bytes: Vec<u8> = (0..w * h * 4).map(|i| (i * 9 + 5) as u8).collect();
        let img = LinearImage::from_srgb8(w as u32, h as u32, &bytes).unwrap();
        let px = |x: usize, y: usize| {
            let i = (y * w + x) * 4;
            [bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]
        };
        for turn in [QuarterTurn::Cw90, QuarterTurn::Cw180, QuarterTurn::Cw270] {
            let (nw, nh) = match turn {
                QuarterTurn::Cw180 => (w, h),
                _ => (h, w),
            };
            let mut expect = Vec::new();
            for y in 0..nh {
                for x in 0..nw {
                    let p = match turn {
                        QuarterTurn::Cw90 => px(y, h - 1 - x),
                        QuarterTurn::Cw180 => px(w - 1 - x, h - 1 - y),
                        QuarterTurn::Cw270 => px(w - 1 - y, x),
                    };
                    expect.extend_from_slice(&p);
                }
            }
            let out = rotate(&img, turn);
            assert_eq!(out.to_srgb8(), expect, "{turn:?}");
            for p in out.pixels() {
                assert!(p.iter().all(|c| c.is_finite()));
            }
        }
    }

    #[test]
    fn crop_takes_the_window() {
        let out = crop(&six(), 1, 1, 2, 1).unwrap();
        assert_eq!((out.width(), out.height()), (2, 1));
        assert_eq!(reds(&out), vec![0.5, 0.6]);
        let out = crop(&six(), 0, 0, 2, 2).unwrap();
        assert_eq!(reds(&out), vec![0.1, 0.2, 0.4, 0.5]);
        let full = crop(&six(), 0, 0, 3, 2).unwrap();
        assert_eq!(full, six());
    }

    #[test]
    fn crop_rejects_bad_bounds() {
        let img = six();
        assert!(matches!(
            crop(&img, 0, 0, 0, 1),
            Err(LinearImageError::ZeroDimension { .. })
        ));
        assert!(matches!(
            crop(&img, 0, 0, 1, 0),
            Err(LinearImageError::ZeroDimension { .. })
        ));
        assert!(crop(&img, 2, 0, 2, 1).is_err());
        assert!(crop(&img, 0, 1, 1, 2).is_err());
        assert!(crop(&img, 3, 0, 1, 1).is_err());
        assert!(crop(&img, u32::MAX, 0, 2, 1).is_err());
    }

    #[test]
    fn crop_matches_v1_bytes() {
        let (w, h) = (4usize, 3usize);
        let bytes: Vec<u8> = (0..w * h * 4).map(|i| (i * 7 + 3) as u8).collect();
        let img = LinearImage::from_srgb8(w as u32, h as u32, &bytes).unwrap();
        let (x0, y0, cw, ch) = (1usize, 1usize, 2usize, 2usize);
        let mut expect = Vec::new();
        for y in 0..ch {
            let s = ((y0 + y) * w + x0) * 4;
            expect.extend_from_slice(&bytes[s..s + cw * 4]);
        }
        let out = crop(&img, 1, 1, 2, 2).unwrap();
        assert_eq!(out.to_srgb8(), expect);
    }

    fn v1_size(w: u32, h: u32, deg: f32) -> (u32, u32) {
        let (sin, cos) = (deg as f64).to_radians().sin_cos();
        let (wf, hf) = (w as f64, h as f64);
        (
            (wf * cos.abs() + hf * sin.abs()).ceil().max(1.0) as u32,
            (wf * sin.abs() + hf * cos.abs()).ceil().max(1.0) as u32,
        )
    }

    fn uniform(w: u32, h: u32, px: [f32; 4]) -> LinearImage {
        LinearImage::from_linear_rgba(w, h, vec![px; (w * h) as usize]).unwrap()
    }

    #[test]
    fn straighten_dimensions_match_v1() {
        for &deg in &[0.5f32, 3.0, -7.5, 15.0, 45.0, -45.0, 89.0] {
            for &(w, h) in &[(10u32, 6u32), (1, 1), (7, 13)] {
                let out = straighten(&uniform(w, h, [0.2, 0.3, 0.4, 1.0]), deg).unwrap();
                assert_eq!(straighten_size(w, h, deg), v1_size(w, h, deg));
                assert_eq!((out.width(), out.height()), v1_size(w, h, deg));
            }
        }
    }

    #[test]
    fn straighten_zero_clones_and_rejects_non_finite() {
        let img = six();
        assert_eq!(straighten(&img, 0.0).unwrap(), img);
        assert!(straighten(&img, f32::NAN).is_err());
        assert!(straighten(&img, f32::INFINITY).is_err());
    }

    #[test]
    fn straighten_uniform_opaque_keeps_colour_and_corners_clear() {
        let col = [0.25, 0.5, 0.125, 1.0];
        let out = straighten(&uniform(20, 12, col), 10.0).unwrap();
        let (nw, nh) = (out.width() as usize, out.height() as usize);
        // Centre pixels are interior: exact colour (convex combination of
        // identical values in f64 rounds back to the same f32).
        let c = out.pixels()[(nh / 2) * nw + nw / 2];
        assert_eq!(c, col);
        // All four canvas corners are outside the rotated rectangle.
        for (x, y) in [(0, 0), (nw - 1, 0), (0, nh - 1), (nw - 1, nh - 1)] {
            assert_eq!(out.pixels()[y * nw + x], [0.0; 4]);
        }
        // Every pixel is either transparent or the exact colour.
        for p in out.pixels() {
            assert!(*p == [0.0; 4] || (p[..3] == col[..3] && (p[3] - 1.0).abs() < 1e-6));
            assert!(p.iter().all(|v| v.is_finite()));
        }
    }

    #[test]
    fn straighten_edge_fringe_keeps_source_colour() {
        // Left column opaque red-ish, right column fully transparent with
        // black RGB. Straight interpolation would darken a half-covered
        // sample toward black; premultiplied keeps the colour.
        let c = [0.8f32, 0.4, 0.2];
        let px = vec![
            [c[0], c[1], c[2], 1.0],
            [0.0, 0.0, 0.0, 0.0],
            [c[0], c[1], c[2], 1.0],
            [0.0, 0.0, 0.0, 0.0],
        ];
        let img = LinearImage::from_linear_rgba(2, 2, px).unwrap();
        // Tiny angle: the canvas stays 2x2 and samples sit near pixel
        // centres, so most samples blend the two columns.
        let out = straighten(&img, 1.0).unwrap();
        let mut saw_partial = false;
        for p in out.pixels() {
            if p[3] > 0.01 && p[3] < 0.99 {
                saw_partial = true;
                for k in 0..3 {
                    assert!((p[k] - c[k]).abs() < 1e-5, "fringe darkened: {p:?}");
                }
                // Straight interpolation would give c * alpha, clearly lower.
                assert!(c[0] * p[3] < p[0] - 0.01);
            }
        }
        assert!(saw_partial, "no partial-alpha pixel was produced");
    }

    #[test]
    fn straighten_hand_computed_bilinear_sample() {
        // 2x2 source, deg=1.0. Canvas size: ceil(2cos+2sin) = ceil(2.0348)=3.
        // Check dest pixel (1,1): centre (1.5,1.5), dst centre (1.5,1.5), so
        // rx=ry=0; sx=sy=src_c-0.5 = 0.5. Bilinear at (0.5,0.5): equal 1/4
        // weights, independent of the angle.
        let a = [0.2f32, 0.0, 0.0, 1.0];
        let b = [0.6f32, 0.4, 0.0, 0.5];
        let c = [0.0f32, 0.8, 0.2, 1.0];
        let d = [1.0f32, 0.2, 0.6, 0.25];
        let img = LinearImage::from_linear_rgba(2, 2, vec![a, b, c, d]).unwrap();
        let out = straighten(&img, 1.0).unwrap();
        assert_eq!((out.width(), out.height()), (3, 3));
        let alpha: f64 = (1.0 + 0.5 + 1.0 + 0.25) / 4.0; // 0.6875
        let pm = |ch: usize| -> f64 {
            // premultiplied sum / 4
            [a, b, c, d]
                .iter()
                .map(|p| p[ch] as f64 * p[3] as f64)
                .sum::<f64>()
                / 4.0
        };
        // r: 0.2 + 0.3 + 0 + 0.25 = 0.75 / 4 = 0.1875
        // g: 0 + 0.2 + 0.8 + 0.05 = 1.05 / 4 = 0.2625
        // b: 0 + 0 + 0.2 + 0.15 = 0.35 / 4 = 0.0875
        assert!((pm(0) - 0.1875).abs() < 1e-7);
        let got = out.pixels()[3 + 1];
        let want = [
            (0.1875 / alpha) as f32,
            (0.2625 / alpha) as f32,
            (0.0875 / alpha) as f32,
            alpha as f32,
        ];
        for k in 0..4 {
            assert!(
                (got[k] - want[k]).abs() < 1e-5,
                "ch {k}: {got:?} vs {want:?}"
            );
        }
    }

    #[test]
    fn straighten_zero_alpha_pixels_are_clear_and_all_finite() {
        let img = uniform(5, 5, [0.9, 0.9, 0.9, 0.0]);
        let out = straighten(&img, 20.0).unwrap();
        assert!(out.pixels().iter().all(|p| *p == [0.0; 4]));
    }

    #[test]
    fn parity_zoom_is_the_corner_maximum_and_about_1_13_for_the_dossier_frame() {
        let z = straighten_zoom(1024, 768, 5.85);
        // Hand computed on the box of pixel centres (a = 511.5, b = 383.5).
        let (s, c) = f64::from(5.85f32).to_radians().sin_cos();
        let (a, b) = (511.5f64, 383.5f64);
        let want = ((a * s + b * c) / b).max((a * c + b * s) / a);
        assert!((z - want).abs() < 1e-12, "{z} vs {want}");
        assert!((1.12..1.14).contains(&z), "zoom {z}");
        assert_eq!(straighten_zoom(1024, 768, 0.0), 1.0);
        assert_eq!(straighten_zoom(1, 768, 5.0), 1.0);
        // Symmetric in the sign of the angle.
        assert_eq!(straighten_zoom(64, 48, 7.0), straighten_zoom(64, 48, -7.0));
    }

    #[test]
    fn parity_straighten_keeps_the_size_and_leaves_no_clear_pixel() {
        let col = [0.2, 0.3, 0.4, 1.0];
        for deg in [5.85f32, -5.85, 20.0, -44.0] {
            let img = uniform(40, 30, col);
            let out = straighten_with(&img, deg, true).unwrap();
            assert_eq!((out.width(), out.height()), (40, 30));
            assert!(out.pixels().iter().all(|p| *p == col), "deg {deg}");
        }
        // Non-parity is unchanged: it still grows the canvas.
        let grown = straighten_with(&uniform(40, 30, col), 20.0, false).unwrap();
        assert_eq!(
            (grown.width(), grown.height()),
            straighten_size(40, 30, 20.0)
        );
        assert_eq!(
            grown,
            straighten(&uniform(40, 30, col), 20.0).unwrap(),
            "straighten is straighten_with(false)"
        );
    }

    #[test]
    fn parity_straighten_maps_the_centre_to_the_centre_and_scales_by_the_zoom() {
        // A horizontal ramp on 41 columns: the middle row keeps its centre.
        let px: Vec<[f32; 4]> = (0..41 * 21)
            .map(|i| [(i % 41) as f32 / 40.0, 0.0, 0.0, 1.0])
            .collect();
        let img = LinearImage::from_linear_rgba(41, 21, px).unwrap();
        let out = straighten_with(&img, 3.0, true).unwrap();
        let centre = out.pixels()[10 * 41 + 20][0];
        assert!((centre - 0.5).abs() < 1e-4, "{centre}");
        // Zoomed in: the ramp spans less of the source, so the output's left
        // edge is brighter than the source's.
        assert!(out.pixels()[10 * 41][0] > 0.0);
    }
}
