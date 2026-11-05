//! The non-flat fixture guard, Phase 4 contract requirement Q13.
//!
//! A flat fixture passes L-infinity and MAE under a one-pixel shift, so every
//! alignment-sensitive comparison runs [`assert_non_flat`] on its expected image
//! and [`assert_shift_fails`] through its own comparison function. The self-test
//! is the check that matters: the constant only stops a fixture reaching a
//! comparison it had no chance of passing honestly.
//!
//! Included by `#[path]`, so pixel tests in other crates can reach it.

#![allow(dead_code)]

/// The guard's multiplier on a comparison's MAE bound. At 1.0 a shift's MAE would
/// sit exactly on an "at most" bound and pass.
pub const NON_FLAT_K: f64 = 2.0;

fn pixel(rgba: &[u8], width: u32, x: u32, y: u32) -> &[u8] {
    let at = (y as usize * width as usize + x as usize) * 4;
    &rgba[at..at + 4]
}

/// The mean absolute difference between neighbours along each axis, over R, G and
/// B. Alpha is excluded, and Q4's geometry assertion covers it instead. Returns
/// `(horizontal, vertical)`.
pub fn axis_energy(rgba: &[u8], width: u32, height: u32) -> (f64, f64) {
    assert_eq!(rgba.len(), width as usize * height as usize * 4);
    let along = |dx: u32, dy: u32| -> f64 {
        let (mut sum, mut count) = (0u64, 0u64);
        for y in 0..height - dy {
            for x in 0..width - dx {
                let (a, b) = (pixel(rgba, width, x, y), pixel(rgba, width, x + dx, y + dy));
                for c in 0..3 {
                    sum += u64::from(a[c].abs_diff(b[c]));
                    count += 1;
                }
            }
        }
        sum as f64 / count.max(1) as f64
    };
    (along(1, 0), along(0, 1))
}

/// Refuse a fixture too flat for a comparison whose MAE bound is `mae_bound`. Call
/// it on the comparison's expected image, in the state the comparison holds it,
/// never on the source fixture.
pub fn assert_non_flat(rgba: &[u8], width: u32, height: u32, mae_bound: f64) {
    let (horizontal, vertical) = axis_energy(rgba, width, height);
    let floor = NON_FLAT_K * mae_bound;
    assert!(
        horizontal >= floor && vertical >= floor,
        "fixture too flat: energy {horizontal} and {vertical}, floor {floor}"
    );
}

/// `rgba` moved one pixel along an axis and cropped to the overlap, with the
/// matching crop of the original. Returns `(moved, original, width, height)`.
fn one_pixel_shift(
    rgba: &[u8],
    width: u32,
    height: u32,
    dx: u32,
    dy: u32,
) -> (Vec<u8>, Vec<u8>, u32, u32) {
    let (w, h) = (width - dx, height - dy);
    let (mut moved, mut original) = (Vec::new(), Vec::new());
    for y in 0..h {
        for x in 0..w {
            moved.extend_from_slice(pixel(rgba, width, x + dx, y + dy));
            original.extend_from_slice(pixel(rgba, width, x, y));
        }
    }
    (moved, original, w, h)
}

/// The self-test: a one-pixel shift of `expected`, on each axis, must fail
/// `passes`, the same comparison function the guarded test uses. If a shift
/// passes, the fixture is unusable whatever the guard said. For a resampled
/// comparison inject the shift upstream instead, since this helper shifts the
/// image at 1:1.
pub fn assert_shift_fails(
    expected: &[u8],
    width: u32,
    height: u32,
    passes: impl Fn(&[u8], &[u8]) -> bool,
) {
    for (dx, dy, axis) in [(1, 0, "horizontal"), (0, 1, "vertical")] {
        let (moved, original, _, _) = one_pixel_shift(expected, width, height, dx, dy);
        assert!(
            !passes(&moved, &original),
            "a one-pixel {axis} shift passed the oracle, so this fixture proves nothing"
        );
    }
}
