//! Collage layout generation.

use crate::layout::{LayoutDocument, Orientation, OutputProfile, PaperSize};
use crate::OutputError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CollageMode {
    Grid { rows: u8, cols: u8 },
    Mosaic { seed: u64 },
    FrameMosaic { center_index: usize, seed: u64 },
    ContactSheet { cols: u8, show_captions: bool },
}

impl CollageMode {
    /// The serialized mode token. Parameters travel separately, so there is
    /// no parser.
    pub fn token(&self) -> &'static str {
        match self {
            CollageMode::Grid { .. } => "grid",
            CollageMode::Mosaic { .. } => "mosaic",
            CollageMode::FrameMosaic { .. } => "frame_mosaic",
            CollageMode::ContactSheet { .. } => "contact_sheet",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CollageSpec {
    pub mode: CollageMode,
    pub paper: PaperSize,
    pub orientation: Orientation,
    pub dpi: u32,
    pub spacing_pt: f32,
    pub background_rgba8: [u8; 4],
    pub profile: OutputProfile,
    /// 1..=`MAX_COLLAGE_INPUTS`.
    pub input_count: usize,
}

pub fn layout_collage(_spec: &CollageSpec) -> Result<LayoutDocument, OutputError> {
    todo!()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_tokens_match_the_plan() {
        assert_eq!(CollageMode::Grid { rows: 1, cols: 1 }.token(), "grid");
        assert_eq!(CollageMode::Mosaic { seed: 0 }.token(), "mosaic");
        assert_eq!(
            CollageMode::FrameMosaic {
                center_index: 0,
                seed: 0
            }
            .token(),
            "frame_mosaic"
        );
        assert_eq!(
            CollageMode::ContactSheet {
                cols: 1,
                show_captions: false
            }
            .token(),
            "contact_sheet"
        );
    }
}
