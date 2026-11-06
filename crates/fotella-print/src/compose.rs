//! The band composer: fills one horizontal strip of a page from the sources.

use fotella_core::CancelToken;

use crate::layout::LayoutDocument;
use crate::{OutputError, OutputSources};

/// Compose band `band_index` of page `page_index` as RGBA8 rows.
pub fn compose_band(
    _doc: &LayoutDocument,
    _sources: &OutputSources,
    _page_index: usize,
    _band_index: u32,
    _cancel: &CancelToken,
) -> Result<Vec<u8>, OutputError> {
    todo!()
}
