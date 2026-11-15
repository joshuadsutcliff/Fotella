//! Print Contact Sheet.
//!
//! Picasa's "Print Contact Sheet" is known by its label only (nothing was
//! measured), so this follows the usual shape of one: thumbnails in a grid of
//! `cols` by `rows` per page, the file name under each, an optional title band
//! at the top of every page, on A4 or Letter (any paper works). The pages go
//! out through the normal print/PDF pipeline.

use crate::error::OutputError;
use crate::layout::{
    layout_template, LayoutDocument, MarginPt, PlacementSlot, PrintTemplate, TemplateSpec,
    CONTACT_TITLE_HEIGHT_PT, HEADER_SOURCE,
};

/// The contact sheet's default grid: 4 columns by 5 rows, 20 per page.
pub const DEFAULT_CONTACT_COLS: u8 = 4;
/// See [`DEFAULT_CONTACT_COLS`].
pub const DEFAULT_CONTACT_ROWS: u8 = 5;

/// A contact sheet: the grid, paper and margins come from `base` (whose
/// template must be a [`PrintTemplate::ContactSheet`]; captions are always on),
/// and `title` is drawn in a band at the top of every page when it is not
/// empty.
#[derive(Clone, Debug, PartialEq)]
pub struct ContactSheetSpec {
    pub base: TemplateSpec,
    pub title: Option<String>,
}

/// Lay out the sheet. `names` holds one caption per input, in input order
/// (usually the file names); its length must equal `base.input_count`.
pub fn layout_contact_sheet(
    spec: &ContactSheetSpec,
    names: &[String],
) -> Result<LayoutDocument, OutputError> {
    let PrintTemplate::ContactSheet { rows, cols, .. } = spec.base.template else {
        return Err(OutputError::LayoutBounds(
            "a contact sheet needs the contact sheet template".into(),
        ));
    };
    if names.len() != spec.base.input_count {
        return Err(OutputError::LayoutBounds(format!(
            "{} names for {} inputs",
            names.len(),
            spec.base.input_count
        )));
    }
    let title = spec
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty());
    let band = if title.is_some() {
        CONTACT_TITLE_HEIGHT_PT + spec.base.spacing_pt
    } else {
        0.0
    };
    // Lay the grid out under a taller top margin, then put the real margins
    // back and move the grid down by the band, which leaves room for it.
    let mut inner = spec.base.clone();
    inner.template = PrintTemplate::ContactSheet {
        rows,
        cols,
        show_captions: true,
    };
    inner.margins = MarginPt {
        top: spec.base.margins.top + band,
        ..spec.base.margins
    };
    let mut doc = layout_template(&inner)?;
    doc.margins = spec.base.margins;
    for page in &mut doc.pages {
        for slot in &mut page.slots {
            slot.rect_pt[1] += band;
            slot.caption = Some(names[slot.source_index].clone());
        }
        if let Some(title) = title {
            let width = page.width_pt - spec.base.margins.left - spec.base.margins.right;
            page.slots.insert(
                0,
                PlacementSlot {
                    source_index: HEADER_SOURCE,
                    rect_pt: [0.0, 0.0, width, CONTACT_TITLE_HEIGHT_PT],
                    rotation_quarter_turns: 0,
                    fit: spec.base.fit,
                    caption: Some(title.to_owned()),
                },
            );
        }
    }
    Ok(doc)
}
