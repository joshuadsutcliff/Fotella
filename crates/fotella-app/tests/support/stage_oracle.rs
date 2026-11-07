//! `StageOracle`, the named oracle of Phase 4 (P4-I9).
//!
//! It compares the Edit screen's stage, read through `Harness::stage_pixels`,
//! with an in-process reference. Its parts:
//!
//! - **Tier.** Tier 2 of the contract's section 1 table
//!   (`docs/2026-11-04-phase-4-edit-journal-and-render-contract.md`): a
//!   cross-path pixel check against an in-process reference, pre-display sRGB8,
//!   lossless. The reference is `LinearImage::from_srgb8` ->
//!   `render_linear_diagnostic` -> `to_srgb8`. Tier 1 (bytes identical) is used
//!   beside it for save and reopen idempotence, and that check is not this
//!   oracle.
//! - **Metric.** L-infinity and MAE over R, G and B, alpha excluded, divided by
//!   three (section 12, "Non-flat guard, Q13", Alpha row).
//! - **Bounds.** L-infinity at most [`StageOracle::LINF`] (1 code value) and MAE
//!   at most [`StageOracle::MAE`] (0.02), the section 1 row "Cross-path,
//!   pre-display sRGB8, lossless".
//! - **Paired positive control.** The same comparison against the unedited or
//!   wrong-order state must fail, with MAE at least [`StageOracle::CONTROL_MAE`]
//!   (8.0 globally), the section 1 row "Paired positive control".
//! - **Shift self-test.** At 1:1 a one-pixel shift of the expected image, on
//!   each axis, must fail [`StageOracle::passes`] (`non_flat::assert_shift_fails`),
//!   and `non_flat::assert_non_flat` guards the expected image at
//!   `NON_FLAT_K * MAE`. On a resampled comparison the guard does not predict
//!   what a shift scores (the "Scope of the derivation" row), so the shift is
//!   injected upstream of the resample, on the source pixels, the reference is
//!   rebuilt through the same path, and the same [`StageOracle::passes`] must
//!   fail ([`StageOracle::assert_upstream_shift_fails`]).
//!
//! The reference resample, [`StageOracle::resample`], is written here from the
//! rule the stage's proxy documents (average each output pixel's whole
//! footprint, never upscale). It does not call the UI crate's code.

#![allow(dead_code)]

use fotella_edit::{render_linear_diagnostic, StackRecord};
use fotella_image::linear::LinearImage;

use super::non_flat;

/// One RGBA8 frame: width, height, pixels.
pub type Frame = (u32, u32, Vec<u8>);

/// The named Phase 4 stage oracle. See the module documentation.
pub struct StageOracle;

impl StageOracle {
    /// Tier 2, lossless: L-infinity bound, in code values.
    pub const LINF: u8 = 1;
    /// Tier 2, lossless: MAE bound.
    pub const MAE: f64 = 0.02;
    /// Paired positive control: the least global MAE a control must reach.
    pub const CONTROL_MAE: f64 = 8.0;

    /// `(L-infinity, MAE)` over R, G and B, alpha excluded.
    pub fn distance(actual: &[u8], expected: &[u8]) -> (u8, f64) {
        assert_eq!(actual.len(), expected.len(), "frames of different sizes");
        let (mut linf, mut sum, mut count) = (0u8, 0u64, 0u64);
        for (a, e) in actual
            .as_chunks::<4>()
            .0
            .iter()
            .zip(expected.as_chunks::<4>().0)
        {
            for c in 0..3 {
                let d = a[c].abs_diff(e[c]);
                linf = linf.max(d);
                sum += u64::from(d);
                count += 1;
            }
        }
        (linf, sum as f64 / count.max(1) as f64)
    }

    /// The one comparison function every check of this oracle runs.
    pub fn passes(actual: &[u8], expected: &[u8]) -> bool {
        let (linf, mae) = Self::distance(actual, expected);
        linf <= Self::LINF && mae <= Self::MAE
    }

    /// The in-process reference: `record` rendered from `rgba` by
    /// `render_linear_diagnostic`, back to sRGB8.
    pub fn reference(record: &StackRecord, source: &Frame, source_id: u64) -> Frame {
        let (w, h, rgba) = source;
        let linear = LinearImage::from_srgb8(*w, *h, rgba).expect("a valid source frame");
        let out = render_linear_diagnostic(record, linear, source_id).expect("the reference");
        (out.width(), out.height(), out.to_srgb8())
    }

    /// `source` downscaled to at most `edge` on its long side by averaging each
    /// output pixel's whole footprint, rounded half up. Never upscales.
    pub fn resample(source: &Frame, edge: u32) -> Frame {
        let (sw, sh, rgba) = source;
        let (sw, sh) = (*sw, *sh);
        let long = sw.max(sh).max(1);
        if edge >= long {
            return source.clone();
        }
        let w = ((u64::from(sw) * u64::from(edge) / u64::from(long)) as u32).max(1);
        let h = ((u64::from(sh) * u64::from(edge) / u64::from(long)) as u32).max(1);
        let span = |i: u32, out: u32, src: u32| -> (usize, usize) {
            let (i, out, src) = (i as usize, out as usize, src as usize);
            let lo = i * src / out;
            (lo, ((i + 1) * src / out).max(lo + 1))
        };
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            let (y0, y1) = span(y, h, sh);
            for x in 0..w {
                let (x0, x1) = span(x, w, sw);
                let n = ((x1 - x0) * (y1 - y0)) as u32;
                for c in 0..4 {
                    let mut s = 0u32;
                    for sy in y0..y1 {
                        for sx in x0..x1 {
                            s += u32::from(rgba[(sy * sw as usize + sx) * 4 + c]);
                        }
                    }
                    out.push(((s + n / 2) / n) as u8);
                }
            }
        }
        (w, h, out)
    }

    /// `source` moved by one pixel along an axis, the last row or column
    /// repeated, so its size does not change. This is the upstream shift.
    pub fn shift_source(source: &Frame, dx: u32, dy: u32) -> Frame {
        let (w, h, rgba) = source;
        let mut out = Vec::with_capacity(rgba.len());
        for y in 0..*h {
            for x in 0..*w {
                let (sx, sy) = ((x + dx).min(w - 1), (y + dy).min(h - 1));
                let at = (sy as usize * *w as usize + sx as usize) * 4;
                out.extend_from_slice(&rgba[at..at + 4]);
            }
        }
        (*w, *h, out)
    }

    /// The 1:1 check: the guard on `expected`, the one-pixel shift self-test
    /// through [`StageOracle::passes`] on each axis, then `actual` against
    /// `expected`. Returns the observed distance.
    pub fn assert_matches(what: &str, actual: &Frame, expected: &Frame) -> (u8, f64) {
        let ((w, h, a), (ew, eh, e)) = (actual, expected);
        assert_eq!((w, h), (ew, eh), "{what}: stage and reference frames");
        non_flat::assert_non_flat(e, *w, *h, Self::MAE);
        non_flat::assert_shift_fails(e, *w, *h, Self::passes);
        let (linf, mae) = Self::distance(a, e);
        let energy = non_flat::axis_energy(e, *w, *h);
        eprintln!("{what}: {w}x{h} linf {linf} mae {mae:.6} energy {energy:.3?}");
        assert!(Self::passes(a, e), "{what}: linf {linf} mae {mae}");
        (linf, mae)
    }

    /// The resampled check: the guard on `expected` as the comparison holds
    /// it, after the resample; each upstream-shifted reference in `shifted`
    /// must fail ([`StageOracle::assert_upstream_shift_fails`]); then `actual`
    /// against `expected`. The 1:1 shift is not run here, because the
    /// derivation behind it does not hold on resampled output.
    pub fn assert_matches_resampled(
        what: &str,
        actual: &Frame,
        expected: &Frame,
        shifted: &[Frame],
    ) -> (u8, f64) {
        let ((w, h, a), (ew, eh, e)) = (actual, expected);
        assert_eq!((w, h), (ew, eh), "{what}: stage and reference frames");
        assert!(!shifted.is_empty(), "{what}: no upstream shift to test");
        let energy = non_flat::axis_energy(e, *w, *h);
        non_flat::assert_non_flat(e, *w, *h, Self::MAE);
        for s in shifted {
            Self::assert_upstream_shift_fails(what, actual, s);
        }
        let (linf, mae) = Self::distance(a, e);
        eprintln!("{what}: {w}x{h} linf {linf} mae {mae:.6} energy {energy:.3?}");
        assert!(Self::passes(a, e), "{what}: linf {linf} mae {mae}");
        (linf, mae)
    }

    /// The paired positive control: `actual` against the unedited or
    /// wrong-order state must fail the same comparison and reach
    /// [`StageOracle::CONTROL_MAE`]. Returns the control's MAE.
    pub fn assert_control(what: &str, actual: &Frame, control: &Frame) -> f64 {
        let ((w, h, a), (cw, ch, c)) = (actual, control);
        assert_eq!((w, h), (cw, ch), "{what}: control frame size");
        let (linf, mae) = Self::distance(a, c);
        eprintln!("{what}: control linf {linf} mae {mae:.3}");
        assert!(!Self::passes(a, c), "{what}: the control passed the oracle");
        assert!(
            mae >= Self::CONTROL_MAE,
            "{what}: control mae {mae} below {}",
            Self::CONTROL_MAE
        );
        mae
    }

    /// The resampled self-test: `shifted` is the reference rebuilt from a
    /// source shifted one pixel upstream of the resample. The same comparison
    /// must fail. Returns the shifted reference's distance from `actual`.
    pub fn assert_upstream_shift_fails(what: &str, actual: &Frame, shifted: &Frame) -> (u8, f64) {
        let ((w, h, a), (sw, sh, s)) = (actual, shifted);
        assert_eq!((w, h), (sw, sh), "{what}: shifted reference frame size");
        let (linf, mae) = Self::distance(a, s);
        eprintln!("{what}: upstream shift linf {linf} mae {mae:.4}");
        assert!(
            !Self::passes(a, s),
            "{what}: a one-pixel shift upstream of the resample passed the oracle, \
             so this fixture proves nothing"
        );
        (linf, mae)
    }
}
