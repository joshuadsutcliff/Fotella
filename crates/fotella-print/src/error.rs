//! The output error and its serialized tokens.

use std::path::PathBuf;

use fotella_core::cancel::AdmissionError;
use fotella_core::MemoryError;

#[derive(Debug)]
pub enum OutputError {
    LayoutBounds(String),
    DestinationExists(PathBuf),
    Memory(MemoryError),
    SpoolUnavailable(String),
    SpoolFailed(String),
    ValidationFailed(String),
    SourceChanged { path: PathBuf },
    SourceDecode { path: PathBuf, reason: String },
    Io(String),
    Cancelled,
}

impl OutputError {
    /// The serialized error token (plan section 3.10).
    pub fn token(&self) -> &'static str {
        match self {
            OutputError::LayoutBounds(_) => "layout_bounds",
            OutputError::DestinationExists(_) => "destination_exists",
            OutputError::Memory(_) => "memory_refused",
            OutputError::SpoolUnavailable(_) => "spool_unavailable",
            OutputError::SpoolFailed(_) => "spool_failed",
            OutputError::ValidationFailed(_) => "validation_failed",
            OutputError::SourceChanged { .. } => "source_changed",
            OutputError::SourceDecode { .. } => "source_decode",
            OutputError::Io(_) => "io",
            OutputError::Cancelled => "cancelled",
        }
    }
}

impl std::fmt::Display for OutputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OutputError::LayoutBounds(m) => write!(f, "layout out of bounds: {m}"),
            OutputError::DestinationExists(p) => write!(f, "destination exists: {}", p.display()),
            OutputError::Memory(e) => write!(f, "memory refused: {e}"),
            OutputError::SpoolUnavailable(m) => write!(f, "spool unavailable: {m}"),
            OutputError::SpoolFailed(m) => write!(f, "spool failed: {m}"),
            OutputError::ValidationFailed(m) => write!(f, "validation failed: {m}"),
            OutputError::SourceChanged { path } => {
                write!(f, "source changed during the job: {}", path.display())
            }
            OutputError::SourceDecode { path, reason } => {
                write!(f, "cannot decode {}: {reason}", path.display())
            }
            OutputError::Io(m) => write!(f, "io: {m}"),
            OutputError::Cancelled => f.write_str("cancelled"),
        }
    }
}

impl std::error::Error for OutputError {}

impl From<MemoryError> for OutputError {
    fn from(e: MemoryError) -> Self {
        OutputError::Memory(e)
    }
}

/// Admission outcomes map as follows. `Cancelled` is `cancelled` and
/// `Refused` is `memory_refused`. No frozen token names a wait that outlasted
/// its deadline, and `memory_refused` would claim the budget was too small
/// when another job held the gate or the credit, so `TimedOut` is `io`.
impl From<AdmissionError> for OutputError {
    fn from(e: AdmissionError) -> Self {
        match e {
            AdmissionError::Cancelled => OutputError::Cancelled,
            AdmissionError::Refused(m) => OutputError::Memory(m),
            AdmissionError::TimedOut => OutputError::Io(
                "admission wait timed out before the gate or credit returned".into(),
            ),
        }
    }
}
