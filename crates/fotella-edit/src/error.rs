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

    /// A group handed to `set_group` was malformed. A malformed group read from
    /// a sidecar is [`EditError::Parse`] instead, as any bad journal line is.
    #[error("edit group is invalid: {0}")]
    InvalidGroup(&'static str),

    /// A serialised edit value in a sidecar could not be parsed back into the
    /// typed operation. Carries the raw text so the caller can log it.
    #[error("cannot parse edit value {0:?}")]
    Parse(String),

    /// A version key held a value this build does not know: not an integer, or
    /// a version from the future. Never defaulted, so a newer photo is never
    /// silently rendered with older semantics.
    #[error("unsupported {key} value {value:?}")]
    UnsupportedVersion {
        /// The sidecar key: `schema_version` or `render_version` in the edit
        /// section, `journal_version` in an undo or redo section.
        key: &'static str,
        /// The raw stored value.
        value: String,
    },

    /// The two version keys disagree, or only one of them is present. Valid
    /// pairs are both absent, `1`/`1`, `2`/`2` and `3`/`3`.
    #[error("schema_version {schema} does not match render_version {render}")]
    VersionMismatch {
        /// The stored schema version, or `absent`.
        schema: String,
        /// The stored render version, or `absent`.
        render: String,
    },

    /// The byte loader was handed a record of another render version.
    #[error("record is render version {found}, this loader reads version {expected}")]
    WrongRenderVersion {
        /// The version the loader reads.
        expected: u32,
        /// The version the record carries.
        found: u32,
    },

    /// A stack of this render version holds an op that has not been ported to
    /// it yet. There is no fallback to another version's kernels.
    #[error("op {op} is not available in render version {version}")]
    NotInRenderVersion {
        /// The op's sidecar key.
        op: &'static str,
        /// The render version asked for.
        version: u32,
    },

    /// The float core refused an image or parameter.
    #[error("float core: {0}")]
    Linear(#[from] fotella_image::linear::LinearImageError),

    /// The RAW develop recipe stored in a v2 record is partial or malformed.
    /// A hard error, never a silent drop: a photo that lost its recipe would
    /// develop differently from the one the user saw.
    #[error("raw develop recipe: {0}")]
    RawRecipe(#[from] fotella_image::raw::DevelopError),

    /// Tiled storage refused a tiled render pass.
    #[error("tiled storage: {0}")]
    Tiled(String),

    /// The shared memory governor refused a lease or pressure plan.
    #[error(transparent)]
    Memory(#[from] fotella_core::MemoryError),

    /// A job did not get its turn at the memory gate: the wait timed out or was
    /// cancelled. This is a wait, not a budget shortfall; the budget itself
    /// refused nothing.
    #[error("the job did not get its turn at the memory gate: {reason}")]
    AdmissionWait {
        /// What ended the wait, as the admission error reports it.
        reason: String,
    },

    /// Execution was handed a frame, source or target the accepted plan did
    /// not describe.
    #[error("plan mismatch: {0}")]
    PlanMismatch(String),

    /// The streaming export refused or failed.
    #[error("export: {0}")]
    Export(String),

    /// A record move found sections for the destination file name already in
    /// the target sidecar. Records are never merged, so nothing was changed.
    #[error("sidecar already has records for {section:?}; move refused")]
    RecordsExist {
        /// The first destination section found occupied.
        section: String,
    },

    /// The export destination already existed and was left untouched.
    #[error("export destination already exists: {path}")]
    ExportDestinationExists {
        /// The path that was occupied.
        path: std::path::PathBuf,
    },
}

impl From<fotella_export::ExportError> for EditError {
    fn from(err: fotella_export::ExportError) -> Self {
        match err {
            fotella_export::ExportError::Memory { source } => EditError::Memory(source),
            fotella_export::ExportError::Tiled { source } => EditError::from(source),
            fotella_export::ExportError::DestinationExists { path } => {
                EditError::ExportDestinationExists { path }
            }
            other => EditError::Export(other.to_string()),
        }
    }
}

impl From<fotella_image::tiled::TiledImageError> for EditError {
    fn from(err: fotella_image::tiled::TiledImageError) -> Self {
        match err {
            fotella_image::tiled::TiledImageError::Linear(e) => EditError::Linear(e),
            fotella_image::tiled::TiledImageError::Memory(e) => EditError::Memory(e),
            other => EditError::Tiled(other.to_string()),
        }
    }
}
