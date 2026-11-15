//! Page geometry and layout types. Geometry is in points.

use fotella_image::BuiltinProfile;

use crate::OutputError;

pub const MAX_PAGES_PER_JOB: usize = 64;
pub const MAX_SLOTS_PER_PAGE: usize = 36;
pub const MAX_COLLAGE_INPUTS: usize = 64;
pub const MAX_PRINT_DPI: u32 = 600;
/// A3 at 600 DPI is 69,612,752.
pub const MAX_PAGE_PIXELS: u64 = 70_000_000;
/// Pages are composed in horizontal strips of this many rows.
pub const BAND_ROWS: u32 = 256;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PaperSize {
    Letter,
    Legal,
    Tabloid,
    A4,
    A3,
    Photo4x6,
    Photo5x7,
    Photo8x10,
    /// Bounded to 72.0..=2592.0 pt, and by `MAX_PAGE_PIXELS` at the chosen DPI.
    Custom {
        width_pt: f32,
        height_pt: f32,
    },
}

impl PaperSize {
    /// The serialized token (plan section 3.10).
    pub fn token(&self) -> String {
        match self {
            PaperSize::Letter => "letter".to_string(),
            PaperSize::Legal => "legal".to_string(),
            PaperSize::Tabloid => "tabloid".to_string(),
            PaperSize::A4 => "a4".to_string(),
            PaperSize::A3 => "a3".to_string(),
            PaperSize::Photo4x6 => "photo_4x6".to_string(),
            PaperSize::Photo5x7 => "photo_5x7".to_string(),
            PaperSize::Photo8x10 => "photo_8x10".to_string(),
            PaperSize::Custom {
                width_pt,
                height_pt,
            } => {
                format!("custom:{width_pt}x{height_pt}")
            }
        }
    }

    /// Parse a token produced by `token`. Range bounds are not checked here.
    pub fn parse(s: &str) -> Option<PaperSize> {
        Some(match s {
            "letter" => PaperSize::Letter,
            "legal" => PaperSize::Legal,
            "tabloid" => PaperSize::Tabloid,
            "a4" => PaperSize::A4,
            "a3" => PaperSize::A3,
            "photo_4x6" => PaperSize::Photo4x6,
            "photo_5x7" => PaperSize::Photo5x7,
            "photo_8x10" => PaperSize::Photo8x10,
            _ => {
                let (w, h) = s.strip_prefix("custom:")?.split_once('x')?;
                PaperSize::Custom {
                    width_pt: w.parse().ok()?,
                    height_pt: h.parse().ok()?,
                }
            }
        })
    }

    /// Portrait width and height in points.
    pub fn size_pt(&self) -> (f32, f32) {
        match self {
            PaperSize::Letter => (612.0, 792.0),
            PaperSize::Legal => (612.0, 1008.0),
            PaperSize::Tabloid => (792.0, 1224.0),
            // ISO 216 sizes are millimetres, 210 x 297 and 297 x 420, at
            // 72 / 25.4 points per millimetre.
            PaperSize::A4 => (595.2756, 841.8898),
            PaperSize::A3 => (841.8898, 1190.5512),
            PaperSize::Photo4x6 => (288.0, 432.0),
            PaperSize::Photo5x7 => (360.0, 504.0),
            PaperSize::Photo8x10 => (576.0, 720.0),
            PaperSize::Custom {
                width_pt,
                height_pt,
            } => (*width_pt, *height_pt),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    Portrait,
    Landscape,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MarginPt {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FitMode {
    Contain,
    Cover,
}

impl FitMode {
    pub fn token(&self) -> &'static str {
        match self {
            FitMode::Contain => "contain",
            FitMode::Cover => "cover",
        }
    }

    pub fn parse(s: &str) -> Option<FitMode> {
        match s {
            "contain" => Some(FitMode::Contain),
            "cover" => Some(FitMode::Cover),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputProfile {
    Srgb,
    DisplayP3,
}

impl OutputProfile {
    pub fn token(&self) -> &'static str {
        match self {
            OutputProfile::Srgb => "srgb",
            OutputProfile::DisplayP3 => "display_p3",
        }
    }

    pub fn parse(s: &str) -> Option<OutputProfile> {
        match s {
            "srgb" => Some(OutputProfile::Srgb),
            "display_p3" => Some(OutputProfile::DisplayP3),
            _ => None,
        }
    }

    /// The built-in `fotella_image` profile this output profile selects.
    pub fn builtin_profile(&self) -> BuiltinProfile {
        match self {
            OutputProfile::Srgb => BuiltinProfile::Srgb,
            OutputProfile::DisplayP3 => BuiltinProfile::DisplayP3,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrintTemplate {
    Single,
    /// `rows * cols <= MAX_SLOTS_PER_PAGE`.
    MultiUp {
        rows: u8,
        cols: u8,
    },
    ContactSheet {
        rows: u8,
        cols: u8,
        show_captions: bool,
    },
}

impl PrintTemplate {
    /// The serialized token. Caption display is not part of the token, so a
    /// parsed contact sheet has `show_captions: false`.
    pub fn token(&self) -> String {
        match self {
            PrintTemplate::Single => "single".to_string(),
            PrintTemplate::MultiUp { rows, cols } => format!("multi_up:{rows}x{cols}"),
            PrintTemplate::ContactSheet { rows, cols, .. } => {
                format!("contact_sheet:{rows}x{cols}")
            }
        }
    }

    pub fn parse(s: &str) -> Option<PrintTemplate> {
        if s == "single" {
            return Some(PrintTemplate::Single);
        }
        let (kind, dims) = s.split_once(':')?;
        let (r, c) = dims.split_once('x')?;
        let (rows, cols) = (r.parse().ok()?, c.parse().ok()?);
        match kind {
            "multi_up" => Some(PrintTemplate::MultiUp { rows, cols }),
            "contact_sheet" => Some(PrintTemplate::ContactSheet {
                rows,
                cols,
                show_captions: false,
            }),
            _ => None,
        }
    }
}

/// The `source_index` of a header slot: a text band with no photo. Its
/// `caption` is the text, drawn over the whole slot rectangle.
pub const HEADER_SOURCE: usize = usize::MAX;

#[derive(Clone, Debug, PartialEq)]
pub struct PlacementSlot {
    /// Index into `OutputSources`.
    pub source_index: usize,
    /// x, y, width, height inside the printable area.
    pub rect_pt: [f32; 4],
    pub rotation_quarter_turns: u8,
    pub fit: FitMode,
    pub caption: Option<String>,
}

impl PlacementSlot {
    /// Whether this slot is a text band with no photo ([`HEADER_SOURCE`]).
    pub fn is_header(&self) -> bool {
        self.source_index == HEADER_SOURCE
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PageLayout {
    pub page_index: usize,
    pub width_pt: f32,
    pub height_pt: f32,
    pub slots: Vec<PlacementSlot>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LayoutDocument {
    pub paper: PaperSize,
    pub orientation: Orientation,
    pub margins: MarginPt,
    pub dpi: u32,
    pub profile: OutputProfile,
    pub background_rgba8: [u8; 4],
    pub pages: Vec<PageLayout>,
}

/// Smallest and largest custom paper side, in points.
pub const CUSTOM_PAPER_MIN_PT: f32 = 72.0;
pub const CUSTOM_PAPER_MAX_PT: f32 = 2592.0;
/// How far a slot edge may lie outside the printable area, in points.
pub const SLOT_EDGE_TOLERANCE_PT: f32 = 0.01;
/// Height of the title band of a contact sheet, in points.
pub const CONTACT_TITLE_HEIGHT_PT: f32 = 28.0;
/// Height reserved at the bottom of a slot for its caption, in points.
pub const CAPTION_HEIGHT_PT: f32 = 14.0;

/// Page width and height in points after `orientation`. Landscape swaps the
/// portrait sides.
pub fn page_size_pt(paper: PaperSize, orientation: Orientation) -> (f32, f32) {
    let (w, h) = paper.size_pt();
    match orientation {
        Orientation::Portrait => (w, h),
        Orientation::Landscape => (h, w),
    }
}

/// Refuse a paper and DPI that the bounds do not allow.
pub fn check_paper_dpi(paper: PaperSize, dpi: u32) -> Result<(), OutputError> {
    if dpi == 0 || dpi > MAX_PRINT_DPI {
        return Err(OutputError::LayoutBounds(format!(
            "dpi {dpi} is outside 1..={MAX_PRINT_DPI}"
        )));
    }
    let (w, h) = paper.size_pt();
    if let PaperSize::Custom { .. } = paper {
        for side in [w, h] {
            if !(CUSTOM_PAPER_MIN_PT..=CUSTOM_PAPER_MAX_PT).contains(&side) {
                return Err(OutputError::LayoutBounds(format!(
                    "custom paper side {side} pt is outside {CUSTOM_PAPER_MIN_PT}..={CUSTOM_PAPER_MAX_PT}"
                )));
            }
        }
    }
    let (pw, ph) = (pt_to_px(w, dpi), pt_to_px(h, dpi));
    if pw.saturating_mul(ph) > MAX_PAGE_PIXELS {
        return Err(OutputError::LayoutBounds(format!(
            "{pw} x {ph} pixels exceeds {MAX_PAGE_PIXELS}"
        )));
    }
    Ok(())
}

/// The one rounding rule from points to pixels: `round(pt * dpi / 72)`, half
/// away from zero, computed in `f64`. Every pixel edge in this crate comes
/// from this function, so two slots that share an edge in points share it in
/// pixels.
pub fn pt_to_px(pt: f32, dpi: u32) -> u64 {
    pt_to_px_f64(f64::from(pt), dpi).max(0) as u64
}

fn pt_to_px_f64(pt: f64, dpi: u32) -> i64 {
    (pt * f64::from(dpi) / 72.0).round() as i64
}

/// A rectangle in whole pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PxRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// The printable area `[x, y, w, h]` in points, or `LayoutBounds` when the
/// margins leave nothing.
pub fn printable_rect_pt(
    page_w: f32,
    page_h: f32,
    margins: MarginPt,
) -> Result<[f32; 4], OutputError> {
    let m = [margins.top, margins.right, margins.bottom, margins.left];
    if m.iter().any(|v| !v.is_finite() || *v < 0.0) {
        return Err(OutputError::LayoutBounds(
            "margins must be finite and not negative".into(),
        ));
    }
    let w = page_w - margins.left - margins.right;
    let h = page_h - margins.top - margins.bottom;
    if w <= 0.0 || h <= 0.0 {
        return Err(OutputError::LayoutBounds(
            "margins leave no printable area".into(),
        ));
    }
    Ok([margins.left, margins.top, w, h])
}

/// A slot rectangle (`rect_pt` is relative to the printable area) in page
/// pixels, clipped to the page. Edges are rounded, not sizes, so slots that
/// share an edge in points share it in pixels.
pub fn slot_px_rect(margins: MarginPt, rect_pt: [f32; 4], dpi: u32, page_px: (u32, u32)) -> PxRect {
    let x0 = f64::from(margins.left) + f64::from(rect_pt[0]);
    let y0 = f64::from(margins.top) + f64::from(rect_pt[1]);
    let x1 = x0 + f64::from(rect_pt[2]);
    let y1 = y0 + f64::from(rect_pt[3]);
    let clip = |v: i64, max: u32| v.clamp(0, i64::from(max)) as u32;
    let (px0, px1) = (
        clip(pt_to_px_f64(x0, dpi), page_px.0),
        clip(pt_to_px_f64(x1, dpi), page_px.0),
    );
    let (py0, py1) = (
        clip(pt_to_px_f64(y0, dpi), page_px.1),
        clip(pt_to_px_f64(y1, dpi), page_px.1),
    );
    PxRect {
        x: px0,
        y: py0,
        w: px1.saturating_sub(px0),
        h: py1.saturating_sub(py0),
    }
}

/// Pixel size of a page. A side beyond `u32` saturates at `u32::MAX` instead
/// of wrapping, so a caller that range checks afterwards still sees it.
pub fn page_px(width_pt: f32, height_pt: f32, dpi: u32) -> (u32, u32) {
    let side = |pt| u32::try_from(pt_to_px(pt, dpi)).unwrap_or(u32::MAX);
    (side(width_pt), side(height_pt))
}

/// Source size after `quarter_turns` clockwise quarter turns.
pub fn rotated_size(w: f32, h: f32, quarter_turns: u8) -> (f32, f32) {
    if quarter_turns % 2 == 1 {
        (h, w)
    } else {
        (w, h)
    }
}

/// Where a source of `src_w` by `src_h` lands in `slot` (`[x, y, w, h]`, any
/// unit), after `quarter_turns` clockwise quarter turns, centred. `Contain`
/// returns a rectangle inside the slot; `Cover` returns one that covers the
/// slot and extends past it, and the slot clips it.
pub fn fit_rect(
    slot: [f32; 4],
    src_w: f32,
    src_h: f32,
    quarter_turns: u8,
    fit: FitMode,
) -> [f32; 4] {
    let (rw, rh) = rotated_size(src_w, src_h, quarter_turns);
    let (sx, sy) = (
        f64::from(slot[2]) / f64::from(rw),
        f64::from(slot[3]) / f64::from(rh),
    );
    let scale = match fit {
        FitMode::Contain => sx.min(sy),
        FitMode::Cover => sx.max(sy),
    };
    let (w, h) = (f64::from(rw) * scale, f64::from(rh) * scale);
    let x = f64::from(slot[0]) + (f64::from(slot[2]) - w) / 2.0;
    let y = f64::from(slot[1]) + (f64::from(slot[3]) - h) / 2.0;
    [x as f32, y as f32, w as f32, h as f32]
}

/// The pixel form of [`fit_rect`] inside a `slot_w` by `slot_h` raster:
/// `(x, y, w, h)` of the image, where `x` and `y` are negative for `Cover`.
/// The size rounds to whole pixels (at least one) and the offset is the
/// floor of half the difference, so the result is the same on every host.
pub fn fit_px(slot_w: u32, slot_h: u32, rw: u32, rh: u32, fit: FitMode) -> (i64, i64, u32, u32) {
    let (sx, sy) = (
        f64::from(slot_w) / f64::from(rw),
        f64::from(slot_h) / f64::from(rh),
    );
    let scale = match fit {
        FitMode::Contain => sx.min(sy),
        FitMode::Cover => sx.max(sy),
    };
    let w = ((f64::from(rw) * scale).round() as i64).max(1);
    let h = ((f64::from(rh) * scale).round() as i64).max(1);
    let x = (i64::from(slot_w) - w).div_euclid(2);
    let y = (i64::from(slot_h) - h).div_euclid(2);
    (x, y, w as u32, h as u32)
}

/// Parameters of a template layout.
#[derive(Clone, Debug, PartialEq)]
pub struct TemplateSpec {
    pub paper: PaperSize,
    pub orientation: Orientation,
    pub margins: MarginPt,
    pub dpi: u32,
    pub spacing_pt: f32,
    pub background_rgba8: [u8; 4],
    pub profile: OutputProfile,
    pub template: PrintTemplate,
    pub fit: FitMode,
    /// Number of sources, one slot each.
    pub input_count: usize,
}

/// Snap a coordinate in points to a multiple of 1/64 pt. Such values are
/// exact in `f32`, and so are sums and differences of them at page sizes, so
/// two slots that share an edge share its bits and therefore its pixel row.
pub(crate) fn snap_pt(v: f64) -> f32 {
    ((v * 64.0).round() / 64.0) as f32
}

/// Cells of `rows` by `cols` over `area` (`[x, y, w, h]`), separated by
/// `spacing`, in reading order. Cell `c` starts at `c * (cell + spacing)`
/// from the area origin. Every edge is snapped with [`snap_pt`].
pub(crate) fn grid_cells(area: [f32; 4], rows: usize, cols: usize, spacing: f32) -> Vec<[f32; 4]> {
    let cw = (f64::from(area[2]) - f64::from(spacing) * (cols as f64 - 1.0)) / cols as f64;
    let ch = (f64::from(area[3]) - f64::from(spacing) * (rows as f64 - 1.0)) / rows as f64;
    let mut out = Vec::with_capacity(rows * cols);
    for r in 0..rows {
        for c in 0..cols {
            let x0 = f64::from(area[0]) + c as f64 * (cw + f64::from(spacing));
            let y0 = f64::from(area[1]) + r as f64 * (ch + f64::from(spacing));
            let (sx0, sx1) = (snap_pt(x0), snap_pt(x0 + cw));
            let (sy0, sy1) = (snap_pt(y0), snap_pt(y0 + ch));
            out.push([sx0, sy0, sx1 - sx0, sy1 - sy0]);
        }
    }
    out
}

/// Lay out `Single`, `MultiUp` and `ContactSheet` pages. A contact sheet
/// with captions labels each slot with its 1-based source number, and the
/// slot rectangle includes the caption strip ([`CAPTION_HEIGHT_PT`]).
pub fn layout_template(spec: &TemplateSpec) -> Result<LayoutDocument, OutputError> {
    check_paper_dpi(spec.paper, spec.dpi)?;
    if spec.input_count == 0 {
        return Err(OutputError::LayoutBounds("no inputs".into()));
    }
    if !spec.spacing_pt.is_finite() || spec.spacing_pt < 0.0 {
        return Err(OutputError::LayoutBounds(
            "spacing must be finite and not negative".into(),
        ));
    }
    let (pw, ph) = page_size_pt(spec.paper, spec.orientation);
    let area = printable_rect_pt(pw, ph, spec.margins)?;
    let (rows, cols, captions) = match spec.template {
        PrintTemplate::Single => (1usize, 1usize, false),
        PrintTemplate::MultiUp { rows, cols } => (usize::from(rows), usize::from(cols), false),
        PrintTemplate::ContactSheet {
            rows,
            cols,
            show_captions,
        } => (usize::from(rows), usize::from(cols), show_captions),
    };
    if rows == 0 || cols == 0 || rows * cols > MAX_SLOTS_PER_PAGE {
        return Err(OutputError::LayoutBounds(format!(
            "{rows} x {cols} slots is outside 1..={MAX_SLOTS_PER_PAGE}"
        )));
    }
    let per_page = rows * cols;
    let pages = spec.input_count.div_ceil(per_page);
    if pages > MAX_PAGES_PER_JOB {
        return Err(OutputError::LayoutBounds(format!(
            "{pages} pages exceeds {MAX_PAGES_PER_JOB}"
        )));
    }
    // Slot rectangles are relative to the printable area, so the grid starts
    // at its origin; the margins are added once, by `slot_px_rect`.
    let cells = grid_cells([0.0, 0.0, area[2], area[3]], rows, cols, spec.spacing_pt);
    if cells.iter().any(|c| c[2] <= 0.0 || c[3] <= 0.0) {
        return Err(OutputError::LayoutBounds(
            "spacing leaves no room for the slots".into(),
        ));
    }
    let mut out = Vec::with_capacity(pages);
    for page_index in 0..pages {
        let mut slots = Vec::new();
        for (k, cell) in cells.iter().enumerate() {
            let source_index = page_index * per_page + k;
            if source_index >= spec.input_count {
                break;
            }
            slots.push(PlacementSlot {
                source_index,
                rect_pt: *cell,
                rotation_quarter_turns: 0,
                fit: spec.fit,
                caption: captions.then(|| (source_index + 1).to_string()),
            });
        }
        out.push(PageLayout {
            page_index,
            width_pt: pw,
            height_pt: ph,
            slots,
        });
    }
    Ok(LayoutDocument {
        paper: spec.paper,
        orientation: spec.orientation,
        margins: spec.margins,
        dpi: spec.dpi,
        profile: spec.profile,
        background_rgba8: spec.background_rgba8,
        pages: out,
    })
}

/// Check a finished document against every bound. `max_slots` is
/// [`MAX_SLOTS_PER_PAGE`] for print pages and [`MAX_COLLAGE_INPUTS`] for a
/// collage raster.
pub fn check_document(doc: &LayoutDocument, max_slots: usize) -> Result<(), OutputError> {
    check_paper_dpi(doc.paper, doc.dpi)?;
    if doc.pages.is_empty() || doc.pages.len() > MAX_PAGES_PER_JOB {
        return Err(OutputError::LayoutBounds(format!(
            "{} pages is outside 1..={MAX_PAGES_PER_JOB}",
            doc.pages.len()
        )));
    }
    for page in &doc.pages {
        if page.slots.len() > max_slots {
            return Err(OutputError::LayoutBounds(format!(
                "{} slots on page {} exceeds {max_slots}",
                page.slots.len(),
                page.page_index
            )));
        }
        // The page must be the paper, turned as the document says.
        let (paper_w, paper_h) = page_size_pt(doc.paper, doc.orientation);
        let tolerance = SLOT_EDGE_TOLERANCE_PT;
        let same = |a: f32, b: f32| a.is_finite() && (a - b).abs() <= tolerance;
        if !same(page.width_pt, paper_w) || !same(page.height_pt, paper_h) {
            return Err(OutputError::LayoutBounds(format!(
                "page {} is {} x {} pt, not the paper's {paper_w} x {paper_h} pt",
                page.page_index, page.width_pt, page.height_pt
            )));
        }
        // Range check in u64 before any cast to u32.
        let (w64, h64) = (
            pt_to_px(page.width_pt, doc.dpi),
            pt_to_px(page.height_pt, doc.dpi),
        );
        if w64 == 0 || h64 == 0 || w64.saturating_mul(h64) > MAX_PAGE_PIXELS {
            return Err(OutputError::LayoutBounds(format!(
                "page {} is {w64} x {h64} pixels",
                page.page_index
            )));
        }
        let size = (w64 as u32, h64 as u32);
        let area = printable_rect_pt(page.width_pt, page.height_pt, doc.margins)?;
        for slot in &page.slots {
            if slot.rotation_quarter_turns > 3 {
                return Err(OutputError::LayoutBounds(
                    "rotation is 0..=3 quarter turns".into(),
                ));
            }
            let r = slot.rect_pt;
            let sane = r.iter().all(|v| v.is_finite())
                && r[2] > 0.0
                && r[3] > 0.0
                && r[0] >= -SLOT_EDGE_TOLERANCE_PT
                && r[1] >= -SLOT_EDGE_TOLERANCE_PT
                && r[0] + r[2] <= area[2] + SLOT_EDGE_TOLERANCE_PT
                && r[1] + r[3] <= area[3] + SLOT_EDGE_TOLERANCE_PT;
            if !sane {
                return Err(OutputError::LayoutBounds(format!(
                    "slot {:?} on page {} is not inside the printable area",
                    slot.rect_pt, page.page_index
                )));
            }
            let px = slot_px_rect(doc.margins, slot.rect_pt, doc.dpi, size);
            if px.w == 0 || px.h == 0 {
                return Err(OutputError::LayoutBounds(format!(
                    "slot {:?} on page {} rounds to {} x {} pixels at {} DPI",
                    slot.rect_pt, page.page_index, px.w, px.h, doc.dpi
                )));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paper_tokens_round_trip() {
        for p in [
            PaperSize::Letter,
            PaperSize::Legal,
            PaperSize::Tabloid,
            PaperSize::A4,
            PaperSize::A3,
            PaperSize::Photo4x6,
            PaperSize::Photo5x7,
            PaperSize::Photo8x10,
            PaperSize::Custom {
                width_pt: 100.5,
                height_pt: 200.0,
            },
        ] {
            assert_eq!(PaperSize::parse(&p.token()), Some(p));
        }
        assert_eq!(PaperSize::parse("bogus"), None);
        assert_eq!(PaperSize::Photo4x6.token(), "photo_4x6");
    }

    #[test]
    fn template_tokens_round_trip() {
        for t in [
            PrintTemplate::Single,
            PrintTemplate::MultiUp { rows: 2, cols: 3 },
            PrintTemplate::ContactSheet {
                rows: 4,
                cols: 5,
                show_captions: false,
            },
        ] {
            assert_eq!(PrintTemplate::parse(&t.token()), Some(t));
        }
        assert_eq!(PrintTemplate::parse("multi_up:2"), None);
    }

    #[test]
    fn fit_and_profile_tokens_round_trip() {
        for f in [FitMode::Contain, FitMode::Cover] {
            assert_eq!(FitMode::parse(f.token()), Some(f));
        }
        for p in [OutputProfile::Srgb, OutputProfile::DisplayP3] {
            assert_eq!(OutputProfile::parse(p.token()), Some(p));
        }
        assert_eq!(OutputProfile::Srgb.builtin_profile(), BuiltinProfile::Srgb);
        assert_eq!(
            OutputProfile::DisplayP3.builtin_profile(),
            BuiltinProfile::DisplayP3
        );
    }
}
