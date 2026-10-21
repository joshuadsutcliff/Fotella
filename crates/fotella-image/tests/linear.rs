//! Tests for the float core: construction, the sRGB transfer, exposure, and the
//! clip-only-at-output rule.

use std::path::PathBuf;

use fotella_image::linear::exposure;
use fotella_image::{LinearImage, LinearImageError};

/// Temp file removed on drop so tests clean up on every path.
struct Temp(PathBuf);
impl Temp {
    fn new(name: &str, bytes: &[u8]) -> Temp {
        let dir = std::env::temp_dir().join(format!("fotella-linear-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        Temp(p)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let _ = std::fs::remove_dir(self.0.parent().unwrap());
    }
}

/// Photo-like 64x48 RGBA8: smooth gradients on all channels, a saturated
/// block, a near-black toe block, and varying alpha.
fn synth_png() -> Vec<u8> {
    let (w, h) = (64u32, 48u32);
    let mut img = image::RgbaImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let mut p = [
                (x * 255 / (w - 1)) as u8,
                (y * 255 / (h - 1)) as u8,
                ((x + y) * 255 / (w + h - 2)) as u8,
                (64 + (x * 191 / (w - 1))) as u8,
            ];
            if (4..16).contains(&x) && (4..16).contains(&y) {
                p[..3].copy_from_slice(&[255, 0, 255]);
            }
            if (40..60).contains(&x) && (28..44).contains(&y) {
                let t = ((x + y) % 12) as u8;
                p[..3].copy_from_slice(&[t, t / 2, t / 3]);
            }
            img.put_pixel(x, y, image::Rgba(p));
        }
    }
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

#[test]
fn float_exposure_vertical_slice_matches_reference() {
    let file = Temp::new("slice.png", &synth_png());
    let decoded = fotella_image::decode_file(&file.0).unwrap();
    let src = &decoded.rgba;

    // Reference, computed independently of the crate in f64: IEC 61966-2-1
    // decode of each source byte / 255, multiply by 2^stops, clamp 0..=1,
    // IEC 61966-2-1 encode, * 255, round. Alpha passes through unchanged.
    // Tolerance is 1 code value: f32 vs f64 rounding only flips a result where
    // the exact value sits within ~1e-4 of a .5 boundary.
    fn dec(b: u8) -> f64 {
        let x = b as f64 / 255.0;
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    }
    fn enc(v: f64) -> u8 {
        let v = v.clamp(0.0, 1.0);
        let e = if v <= 0.0031308 {
            12.92 * v
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        };
        (e * 255.0).round() as u8
    }

    for stops in [-2.0f32, -0.5, 0.0, 0.5, 1.0, 2.0] {
        let mut lin = LinearImage::from_decoded(&decoded).unwrap();
        exposure(&mut lin, stops).unwrap();
        let out = lin.to_srgb8();
        assert_eq!(out.len(), src.len());

        let gain = 2f64.powf(stops as f64);
        let (mut max_diff, mut mismatched) = (0i32, 0usize);
        for (i, (&o, &s)) in out.iter().zip(src.iter()).enumerate() {
            let want = if i % 4 == 3 { s } else { enc(dec(s) * gain) };
            let d = (o as i32 - want as i32).abs();
            max_diff = max_diff.max(d);
            if d != 0 {
                mismatched += 1;
            }
            if i % 4 == 3 {
                assert_eq!(o, s, "alpha must pass through at stops {stops}");
            }
        }
        eprintln!(
            "stops {stops:+.1}: max diff {max_diff}, mismatched {mismatched} of {} samples",
            out.len()
        );
        assert!(max_diff <= 1, "stops {stops}: max diff {max_diff}");
        assert!(
            (mismatched as f64) <= out.len() as f64 * 0.001,
            "stops {stops}: {mismatched} mismatched samples"
        );
        if stops == 0.0 {
            assert_eq!(&out, src, "stops 0 must reproduce the decoded bytes");
        }
    }
}

#[test]
fn round_trip_at_exposure_zero_is_exact_for_every_byte() {
    let mut rgba = Vec::new();
    for v in 0..=255u8 {
        rgba.extend_from_slice(&[v, v, v, v]);
    }
    let mut img = LinearImage::from_srgb8(256, 1, &rgba).unwrap();
    exposure(&mut img, 0.0).unwrap();
    assert_eq!(img.to_srgb8(), rgba);
}

#[test]
fn srgb16_round_trips_to_matching_srgb8() {
    for v in 0..=255u16 {
        let w = v * 257;
        let img = LinearImage::from_srgb16(1, 1, &[w, w, w, w]).unwrap();
        let b = v as u8;
        assert_eq!(img.to_srgb8(), vec![b, b, b, b], "value {v}");
    }
}

#[test]
fn clipping_happens_only_at_output() {
    let mut img = LinearImage::from_srgb8(1, 1, &[250, 250, 250, 255]).unwrap();
    exposure(&mut img, 5.0).unwrap();
    assert_eq!(img.to_srgb8(), vec![255, 255, 255, 255]);
    assert!(img.pixels()[0][..3].iter().all(|&c| c > 1.0));

    let src = [250u8, 240, 255, 200];
    let mut img = LinearImage::from_srgb8(1, 1, &src).unwrap();
    exposure(&mut img, 2.0).unwrap();
    exposure(&mut img, -2.0).unwrap();
    assert_eq!(img.to_srgb8(), src.to_vec());

    let mut img = LinearImage::from_srgb8(1, 1, &[100, 5, 0, 255]).unwrap();
    exposure(&mut img, -3.0).unwrap();
    assert!(img.pixels()[0][..3].iter().all(|&c| c >= 0.0));
    let out = img.to_srgb8();
    assert!(out[0] < 100 && out[1] <= 5 && out[2] == 0);
}

#[test]
fn alpha_is_straight_and_untouched() {
    let rgba = [
        200u8, 100, 50, 0, //
        200, 100, 50, 128, //
        200, 100, 50, 255,
    ];
    let mut img = LinearImage::from_srgb8(3, 1, &rgba).unwrap();
    let before: Vec<u32> = img.pixels().iter().map(|p| p[3].to_bits()).collect();
    let colour0 = img.pixels()[0];
    exposure(&mut img, 1.0).unwrap();
    let after: Vec<u32> = img.pixels().iter().map(|p| p[3].to_bits()).collect();
    assert_eq!(before, after);
    let out = img.to_srgb8();
    assert_eq!([out[3], out[7], out[11]], [0, 128, 255]);
    // The alpha-0 pixel keeps its colour: exactly doubled, not zeroed.
    let p0 = img.pixels()[0];
    for c in 0..3 {
        assert!(p0[c] > 0.0);
        assert_eq!(p0[c], colour0[c] * 2.0);
    }
}

#[test]
fn dimension_mismatch_is_refused_not_panicking() {
    assert_eq!(
        LinearImage::from_srgb8(2, 2, &[0; 15]).unwrap_err(),
        LinearImageError::DimensionMismatch {
            width: 2,
            height: 2,
            expected: 16,
            actual: 15
        }
    );
    assert!(matches!(
        LinearImage::from_srgb8(0, 5, &[]).unwrap_err(),
        LinearImageError::ZeroDimension { .. }
    ));
    let huge = LinearImage::from_srgb8(u32::MAX, u32::MAX, &[]).unwrap_err();
    assert!(matches!(
        huge,
        LinearImageError::SizeOverflow { .. } | LinearImageError::DimensionMismatch { .. }
    ));
    assert!(LinearImage::from_srgb16(u32::MAX, u32::MAX, &[]).is_err());
    assert!(LinearImage::from_linear_rgba(u32::MAX, u32::MAX, Vec::new()).is_err());

    assert_eq!(
        LinearImage::from_linear_rgba(1, 1, vec![[f32::NAN, 0.0, 0.0, 1.0]]).unwrap_err(),
        LinearImageError::NonFiniteSample { index: 0 }
    );
    assert_eq!(
        LinearImage::from_linear_rgba(1, 2, vec![[0.0; 4], [0.0, 0.0, 0.0, 1.5]]).unwrap_err(),
        LinearImageError::AlphaOutOfRange { index: 1 }
    );

    let mut img = LinearImage::from_srgb8(1, 1, &[10, 20, 30, 40]).unwrap();
    let snapshot = img.clone();
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert!(matches!(
            exposure(&mut img, bad).unwrap_err(),
            LinearImageError::NonFiniteParameter { name: "stops", .. }
        ));
        assert_eq!(img, snapshot);
    }
    // Finite stops whose gain overflows is also refused untouched.
    assert!(matches!(
        exposure(&mut img, 1000.0).unwrap_err(),
        LinearImageError::NonFiniteParameter { .. }
    ));
    assert_eq!(img, snapshot);
}
