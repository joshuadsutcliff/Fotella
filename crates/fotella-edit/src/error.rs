//! Error types for `fotella-edit`.

/// Result alias used throughout the crate.
pub type Result<T> = std::result::Result<T, EditError>;

/// Errors produced while building, applying or serialising an edit stack.
#[derive(Debug, thiserror::Error, PartialEq)]
pub enum EditError {
    /// A parameter was outside the operation's declared bounds.
    ///
    /// The value is reported alongside the inclusive `[min, max]` it violated,
    /// so a caller (or an AI proposal under the design's bounds-check rule,
    /// section 9) gets an actionable message rather than a silent clamp.
    #[error("{op}: value {value} is out of bounds [{min}, {max}]")]
    OutOfBounds {
        /// Name of the operation whose bound was violated.
        op: &'static str,
        /// The offending value.
        value: f32,
        /// Inclusive lower bound.
        min: f32,
        /// Inclusive upper bound.
        max: f32,
    },

    /// A crop rectangle was malformed: non-finite, negative, inverted, or
    /// outside the unit square. Crops are stored in normalised `[0, 1]` image
    /// coordinates so they survive a resize or a thumbnail without a pixel
    /// dimension to anchor to.
    #[error("crop rectangle is invalid: {0}")]
    InvalidCrop(&'static str),

    /// A text box string or font family was too long, or the family blank.
    #[error("text box is invalid: {0}")]
    InvalidText(&'static str),

    /// A retouch list held more patches than the cap allows.
    #[error("retouch is invalid: {0}")]
    InvalidRetouch(&'static str),

    /// A serialised edit value in a sidecar could not be parsed back into the
    /// typed operation. Carries the raw text so the caller can log it.
    #[error("cannot parse edit value {0:?}")]
    Parse(String),
}
