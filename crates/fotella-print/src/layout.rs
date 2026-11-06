//! Page geometry and layout types. Geometry is in points.

use fotella_image::BuiltinProfile;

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
        todo!()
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
