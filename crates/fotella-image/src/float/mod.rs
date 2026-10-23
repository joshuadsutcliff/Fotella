//! Render version 2 float kernels.
//!
//! Each kernel is `fn(&mut LinearImage, params) -> Result<(), LinearImageError>`;
//! geometry kernels return a new `LinearImage` instead. Parameters are
//! validated before any pixel is touched, so an error leaves the image
//! unchanged. RGB is never clamped inside a kernel: clipping happens only in
//! `LinearImage::to_srgb8`. Alpha is bit-identical after every kernel except
//! `straighten`, which resamples the image and interpolates alpha with colour,
//! and text compositing, which draws over the image and may raise alpha.
//!
//! The render version 1 byte kernels in `ops` are frozen and unaffected.

use crate::linear::LinearImageError;

pub mod composite;
pub mod effects;
pub mod geometry;
pub mod tone;

/// Reject a non-finite kernel parameter with
/// [`LinearImageError::NonFiniteParameter`].
#[allow(dead_code)]
pub(crate) fn check_finite(name: &'static str, value: f32) -> Result<(), LinearImageError> {
    if value.is_finite() {
        Ok(())
    } else {
        Err(LinearImageError::NonFiniteParameter { name, value })
    }
}

/// Keep a computed channel finite: return `v` if finite, otherwise saturate to
/// `f32::MAX` with the sign of `prior` (the channel before the edit), as
/// `linear::exposure` does.
#[allow(dead_code)]
pub(crate) fn finite_or_saturate(v: f32, prior: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        f32::MAX.copysign(prior)
    }
}
