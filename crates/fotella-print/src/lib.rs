//! Print, PDF and collage output (Phase 6A skeleton: signatures only).

pub mod collage;
pub mod compose;
pub mod layout;
pub mod pdf;
pub mod spool;
pub mod validate;

use std::num::NonZeroU32;
use std::path::PathBuf;

use fotella_core::durable::{Durability, SourceStat};
use fotella_core::output::OutputJobId;
use fotella_core::MemoryError;
use fotella_image::SourceColour;

/// Where an output job delivers its result.
#[derive(Clone, Debug, PartialEq)]
pub enum OutputTarget {
    PdfFile {
        path: PathBuf,
    },
    RasterFile {
        path: PathBuf,
        format: fotella_export::ExportFormat,
    },
    PrintSpool {
        queue: String,
        title: String,
        copies: NonZeroU32,
    },
}

/// Captured by the app at enqueue. The composer reads only this, so bands and
/// pages cannot mix file versions, edits or captions.
#[derive(Clone, Debug)]
pub struct OutputSource {
    pub path: PathBuf,
    pub content_hash: [u8; 32],
    /// The stat taken at enqueue, from `fotella_core::durable::stat_source`.
    pub stat: SourceStat,
    /// The file key taken at enqueue, from `fotella_core::durable::file_key`.
    pub file_key: [u8; 16],
    pub edit_record: Vec<u8>,
    pub metadata: Vec<u8>,
    pub colour: SourceColour,
}

#[derive(Clone, Debug)]
pub struct OutputSources(pub Vec<OutputSource>);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpoolJobReceipt {
    pub queue_name: String,
    pub job_id: String,
    pub nonce: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputReport {
    pub job_id: OutputJobId,
    pub pages_written: usize,
    pub bytes_written: u64,
    pub path: Option<PathBuf>,
    pub durability: Option<Durability>,
    pub spool_receipt: Option<SpoolJobReceipt>,
    pub peak_leased_bytes: u64,
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_tokens_match_the_plan() {
        let p = PathBuf::new();
        let t = [
            OutputError::LayoutBounds(String::new()).token(),
            OutputError::DestinationExists(p.clone()).token(),
            OutputError::SpoolUnavailable(String::new()).token(),
            OutputError::SpoolFailed(String::new()).token(),
            OutputError::ValidationFailed(String::new()).token(),
            OutputError::SourceChanged { path: p.clone() }.token(),
            OutputError::SourceDecode {
                path: p,
                reason: String::new(),
            }
            .token(),
            OutputError::Io(String::new()).token(),
            OutputError::Cancelled.token(),
        ];
        assert_eq!(
            t,
            [
                "layout_bounds",
                "destination_exists",
                "spool_unavailable",
                "spool_failed",
                "validation_failed",
                "source_changed",
                "source_decode",
                "io",
                "cancelled"
            ]
        );
    }
}
