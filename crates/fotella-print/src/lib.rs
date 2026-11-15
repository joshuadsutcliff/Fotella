//! Print, PDF and collage output (Phase 6A skeleton: signatures only).

pub mod collage;
pub mod compose;
pub mod contact;
pub mod error;
pub mod layout;
pub mod pdf;
pub mod spool;
pub mod validate;

pub use compose::{
    admit_document, compose_band, output_record, plan_document, plan_document_with_loader,
    write_raster, write_raster_observed, write_raster_observed_with_loader, BandComposer,
    ComposeStats, ComposeSummary, DocumentPlan, LeasedBand, LinearOutput, LoadedLinear,
    LoaderProbe, RasterSourceLoader, SourceLoader, SourcePlan, SOURCE_RENDER_FLOOR_BYTES,
};
pub use error::OutputError;
pub use pdf::{
    pdf_file_size_bound, write_pdf, write_pdf_observed, write_pdf_observed_with_loader,
    OutputObserver, OutputStage, PDF_MAX_OFFSET,
};
pub use validate::{validate_pdf, validate_pdf_file};

use std::num::NonZeroU32;
use std::path::PathBuf;

use fotella_core::durable::{Durability, SourceStat};
use fotella_core::output::OutputJobId;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_tokens_match_the_plan_all_ten() {
        let p = PathBuf::new();
        let t = [
            OutputError::LayoutBounds(String::new()).token(),
            OutputError::DestinationExists(p.clone()).token(),
            OutputError::from(fotella_core::MemoryError::ArithmeticOverflow {
                context: "token test",
            })
            .token(),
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
                "memory_refused",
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
