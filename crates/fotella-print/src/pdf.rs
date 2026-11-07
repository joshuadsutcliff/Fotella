//! PDF writer: governed raster bands wrapped as ICC-tagged image streams.

use std::path::Path;

use fotella_core::CancelToken;

use crate::layout::LayoutDocument;
use crate::{OutputError, OutputReport, OutputSources};

pub fn write_pdf(
    _doc: &LayoutDocument,
    _sources: &OutputSources,
    _dest: &Path,
    _cancel: &CancelToken,
) -> Result<OutputReport, OutputError> {
    todo!()
}
