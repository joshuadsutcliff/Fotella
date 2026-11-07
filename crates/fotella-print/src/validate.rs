//! PDF structure validator: header, xref, trailer, /Count, /MediaBox, /ICCBased.

use std::path::Path;

use crate::layout::LayoutDocument;
use crate::OutputError;

pub fn validate_pdf(_path: &Path, _doc: &LayoutDocument) -> Result<(), OutputError> {
    todo!()
}
