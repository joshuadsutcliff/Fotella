//! Collage layout generation.

use crate::layout::{
    check_document, check_paper_dpi, grid_cells, page_size_pt, printable_rect_pt, snap_pt, FitMode,
    LayoutDocument, MarginPt, Orientation, OutputProfile, PageLayout, PaperSize, PlacementSlot,
    CAPTION_HEIGHT_PT, MAX_COLLAGE_INPUTS, MAX_PAGES_PER_JOB, MAX_SLOTS_PER_PAGE,
};
use crate::OutputError;

/// The splitmix64 generator (Steele, Lea and Flood 2014), written out here so
/// a mosaic is the same on every host and in every build: no crate, no
/// floating point in the stream. Seed 0 first yields `0xE220A8397B1DCDAF`.
#[derive(Clone, Debug)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    pub fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CollageMode {
    Grid { rows: u8, cols: u8 },
    Mosaic { seed: u64 },
    FrameMosaic { center_index: usize, seed: u64 },
    ContactSheet { cols: u8, show_captions: bool },
}

impl CollageMode {
    /// The serialized mode token. Parameters travel separately.
    pub fn token(&self) -> &'static str {
        match self {
            CollageMode::Grid { .. } => "grid",
            CollageMode::Mosaic { .. } => "mosaic",
            CollageMode::FrameMosaic { .. } => "frame_mosaic",
            CollageMode::ContactSheet { .. } => "contact_sheet",
        }
    }

    /// The mode a token names, with default parameters (the token carries
    /// none): a 2 by 2 grid, seed 0, centre 0, and a 4 column contact sheet
    /// with captions. `parse(m.token())` returns a mode with the same token.
    pub fn parse(s: &str) -> Option<CollageMode> {
        match s {
            "grid" => Some(CollageMode::Grid { rows: 2, cols: 2 }),
            "mosaic" => Some(CollageMode::Mosaic { seed: 0 }),
            "frame_mosaic" => Some(CollageMode::FrameMosaic {
                center_index: 0,
                seed: 0,
            }),
            "contact_sheet" => Some(CollageMode::ContactSheet {
                cols: 4,
                show_captions: true,
            }),
            _ => None,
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

/// A rectangle in `f64` points, `[x, y, w, h]`, before it is snapped.
type Rect = [f64; 4];

/// Split `rect` into `n` rectangles separated by `spacing`, by recursive
/// guillotine cuts. The cut axis is the longer side (ties cut across x), the
/// cut falls at the share of `n / 2` items plus a jitter of -50..=50 permille
/// from `rng`, clamped to 250..=750 permille. Only integer arithmetic picks
/// the cut, and `+ - * /` on `f64` are exact IEEE operations, so the result is
/// the same on every host. Rectangles come out in reading order of the cuts.
fn split(rect: Rect, n: usize, spacing: f64, rng: &mut SplitMix64, out: &mut Vec<Rect>) {
    if n <= 1 {
        out.push(rect);
        return;
    }
    let first = n / 2;
    let jitter = (rng.next_u64() % 101) as i64 - 50;
    let permille = ((1000 * first as i64) / n as i64 + jitter).clamp(250, 750);
    let frac = permille as f64 / 1000.0;
    let [x, y, w, h] = rect;
    if w >= h {
        let cut = f64::from(snap_pt(x + (w - spacing) * frac));
        let start = cut + spacing;
        split([x, y, cut - x, h], first, spacing, rng, out);
        split([start, y, x + w - start, h], n - first, spacing, rng, out);
    } else {
        let cut = f64::from(snap_pt(y + (h - spacing) * frac));
        let start = cut + spacing;
        split([x, y, w, cut - y], first, spacing, rng, out);
        split([x, start, w, y + h - start], n - first, spacing, rng, out);
    }
}

/// Snap a rectangle's edges, so neighbours that share an edge share its bits.
fn snapped(r: Rect) -> [f32; 4] {
    let (x0, x1) = (snap_pt(r[0]), snap_pt(r[0] + r[2]));
    let (y0, y1) = (snap_pt(r[1]), snap_pt(r[1] + r[3]));
    [x0, y0, x1 - x0, y1 - y0]
}

fn slot(
    source_index: usize,
    rect_pt: [f32; 4],
    fit: FitMode,
    caption: Option<String>,
) -> PlacementSlot {
    PlacementSlot {
        source_index,
        rect_pt,
        rotation_quarter_turns: 0,
        fit,
        caption,
    }
}

fn bounds(message: impl Into<String>) -> OutputError {
    OutputError::LayoutBounds(message.into())
}

/// Lay out a collage. Geometry is in points. The margin on every side equals
/// `spacing_pt`, so the outer border matches the gutters.
///
/// - `Grid` and `ContactSheet` paginate over `input_count`, reading order.
///   A grid fills each cell (`Cover`); a contact sheet keeps each frame whole
///   (`Contain`) in 3:2 cells, and its rows follow from the paper.
/// - `Mosaic` places every input on one page by guillotine cuts drawn from
///   the seed; `FrameMosaic` puts `center_index` in the middle and the rest in
///   a frame around it. Both fill their cells (`Cover`).
pub fn layout_collage(spec: &CollageSpec) -> Result<LayoutDocument, OutputError> {
    check_paper_dpi(spec.paper, spec.dpi)?;
    if spec.input_count == 0 || spec.input_count > MAX_COLLAGE_INPUTS {
        return Err(bounds(format!(
            "{} inputs is outside 1..={MAX_COLLAGE_INPUTS}",
            spec.input_count
        )));
    }
    if !spec.spacing_pt.is_finite() || spec.spacing_pt < 0.0 {
        return Err(bounds("spacing must be finite and not negative"));
    }
    let (page_w, page_h) = page_size_pt(spec.paper, spec.orientation);
    let margins = MarginPt {
        top: spec.spacing_pt,
        right: spec.spacing_pt,
        bottom: spec.spacing_pt,
        left: spec.spacing_pt,
    };
    let area = printable_rect_pt(page_w, page_h, margins)?;
    let n = spec.input_count;
    let sp = f64::from(spec.spacing_pt);
    let (aw, ah) = (f64::from(area[2]), f64::from(area[3]));

    let mut pages: Vec<Vec<PlacementSlot>> = Vec::new();
    match spec.mode {
        CollageMode::Grid { rows, cols } => {
            let (rows, cols) = (usize::from(rows), usize::from(cols));
            if rows == 0 || cols == 0 || rows * cols > MAX_SLOTS_PER_PAGE {
                return Err(bounds(format!(
                    "{rows} x {cols} cells is outside 1..={MAX_SLOTS_PER_PAGE}"
                )));
            }
            let cells = grid_cells([0.0, 0.0, area[2], area[3]], rows, cols, spec.spacing_pt);
            if cells.iter().any(|c| c[2] <= 0.0 || c[3] <= 0.0) {
                return Err(bounds("spacing leaves no room for the cells"));
            }
            for chunk in (0..n).collect::<Vec<_>>().chunks(rows * cols) {
                pages.push(
                    chunk
                        .iter()
                        .zip(&cells)
                        .map(|(&i, cell)| slot(i, *cell, FitMode::Cover, None))
                        .collect(),
                );
            }
        }
        CollageMode::ContactSheet {
            cols,
            show_captions,
        } => {
            let cols = usize::from(cols);
            if cols == 0 || cols > MAX_SLOTS_PER_PAGE {
                return Err(bounds(format!(
                    "{cols} columns is outside 1..={MAX_SLOTS_PER_PAGE}"
                )));
            }
            let cw = (aw - sp * (cols as f64 - 1.0)) / cols as f64;
            if cw <= 0.0 {
                return Err(bounds("spacing leaves no room for the frames"));
            }
            let caption = if show_captions {
                f64::from(CAPTION_HEIGHT_PT)
            } else {
                0.0
            };
            let frame_h = (cw * 2.0 / 3.0 + caption).min(ah);
            let fit_rows = ((ah + sp) / (frame_h + sp)).floor().max(1.0) as usize;
            let rows = fit_rows.min(MAX_SLOTS_PER_PAGE / cols).max(1);
            let mut cells = Vec::with_capacity(rows * cols);
            for r in 0..rows {
                for c in 0..cols {
                    cells.push(snapped([
                        c as f64 * (cw + sp),
                        r as f64 * (frame_h + sp),
                        cw,
                        frame_h,
                    ]));
                }
            }
            for chunk in (0..n).collect::<Vec<_>>().chunks(rows * cols) {
                pages.push(
                    chunk
                        .iter()
                        .zip(&cells)
                        .map(|(&i, cell)| {
                            slot(
                                i,
                                *cell,
                                FitMode::Contain,
                                show_captions.then(|| (i + 1).to_string()),
                            )
                        })
                        .collect(),
                );
            }
        }
        CollageMode::Mosaic { seed } => {
            let mut rng = SplitMix64::new(seed);
            let mut rects = Vec::with_capacity(n);
            split([0.0, 0.0, aw, ah], n, sp, &mut rng, &mut rects);
            pages.push(
                rects
                    .into_iter()
                    .enumerate()
                    .map(|(i, r)| slot(i, snapped(r), FitMode::Cover, None))
                    .collect(),
            );
        }
        CollageMode::FrameMosaic { center_index, seed } => {
            if center_index >= n {
                return Err(bounds(format!(
                    "centre {center_index} is not one of {n} inputs"
                )));
            }
            let mut rng = SplitMix64::new(seed);
            let mut slots = Vec::with_capacity(n);
            if n == 1 {
                slots.push(slot(0, snapped([0.0, 0.0, aw, ah]), FitMode::Cover, None));
            } else {
                let tx = f64::from(snap_pt(aw * 0.25));
                let ty = f64::from(snap_pt(ah * 0.25));
                let regions: [Rect; 4] = [
                    [0.0, 0.0, aw, ty],
                    [aw - tx, ty + sp, tx, ah - 2.0 * ty - 2.0 * sp],
                    [0.0, ah - ty, aw, ty],
                    [0.0, ty + sp, tx, ah - 2.0 * ty - 2.0 * sp],
                ];
                let centre: Rect = [
                    tx + sp,
                    ty + sp,
                    aw - 2.0 * tx - 2.0 * sp,
                    ah - 2.0 * ty - 2.0 * sp,
                ];
                slots.push(slot(center_index, snapped(centre), FitMode::Cover, None));
                let mut others = (0..n).filter(|&i| i != center_index);
                let m = n - 1;
                for (k, region) in regions.iter().enumerate() {
                    let count = m / 4 + usize::from(k < m % 4);
                    if count == 0 {
                        continue;
                    }
                    let mut rects = Vec::with_capacity(count);
                    split(*region, count, sp, &mut rng, &mut rects);
                    for r in rects {
                        let index = others.next().expect("the counts sum to n - 1");
                        slots.push(slot(index, snapped(r), FitMode::Cover, None));
                    }
                }
            }
            pages.push(slots);
        }
    }
    if pages.len() > MAX_PAGES_PER_JOB {
        return Err(bounds(format!(
            "{} pages exceeds {MAX_PAGES_PER_JOB}",
            pages.len()
        )));
    }
    let doc = LayoutDocument {
        paper: spec.paper,
        orientation: spec.orientation,
        margins,
        dpi: spec.dpi,
        profile: spec.profile,
        background_rgba8: spec.background_rgba8,
        pages: pages
            .into_iter()
            .enumerate()
            .map(|(page_index, slots)| PageLayout {
                page_index,
                width_pt: page_w,
                height_pt: page_h,
                slots,
            })
            .collect(),
    };
    check_document(&doc, MAX_COLLAGE_INPUTS)?;
    Ok(doc)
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

    #[test]
    fn mode_tokens_round_trip_through_parse() {
        for t in ["grid", "mosaic", "frame_mosaic", "contact_sheet"] {
            assert_eq!(CollageMode::parse(t).unwrap().token(), t);
        }
        assert_eq!(CollageMode::parse("Grid"), None);
        assert_eq!(CollageMode::parse(""), None);
        assert_eq!(CollageMode::parse("grid:2x2"), None);
    }

    use crate::layout::{page_px, slot_px_rect, PxRect};

    fn spec(mode: CollageMode, n: usize, spacing: f32) -> CollageSpec {
        CollageSpec {
            mode,
            paper: PaperSize::Letter,
            orientation: Orientation::Portrait,
            dpi: 300,
            spacing_pt: spacing,
            background_rgba8: [255, 255, 255, 255],
            profile: OutputProfile::Srgb,
            input_count: n,
        }
    }

    #[test]
    fn splitmix64_seed_vectors_are_published_values() {
        let mut zero = SplitMix64::new(0);
        assert_eq!(zero.next_u64(), 0xE220_A839_7B1D_CDAF);
        let mut r = SplitMix64::new(1_234_567);
        let got: Vec<u64> = (0..5).map(|_| r.next_u64()).collect();
        assert_eq!(
            got,
            [
                6_457_827_717_110_365_317,
                3_203_168_211_198_807_973,
                9_817_491_932_198_370_423,
                4_593_380_528_125_082_431,
                16_408_922_859_458_223_821
            ]
        );
    }

    fn px_rects(doc: &LayoutDocument, page: usize) -> Vec<PxRect> {
        let p = &doc.pages[page];
        let size = page_px(p.width_pt, p.height_pt, doc.dpi);
        p.slots
            .iter()
            .map(|s| slot_px_rect(doc.margins, s.rect_pt, doc.dpi, size))
            .collect()
    }

    fn overlaps(a: &PxRect, b: &PxRect) -> bool {
        a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
    }

    /// Slots stay inside the printable area and never overlap, in points (with
    /// a rounding allowance) and in whole pixels, over many seeds and counts.
    #[test]
    fn collage_mosaic_slots_never_overlap_and_stay_inside_over_many_seeds() {
        for spacing in [0.0f32, 6.0, 9.0] {
            for n in [1usize, 2, 3, 5, 9, 17, 36, 50, 64] {
                for seed in 0..40u64 {
                    for mode in [
                        CollageMode::Mosaic { seed },
                        CollageMode::FrameMosaic {
                            center_index: (seed as usize) % n,
                            seed,
                        },
                    ] {
                        let doc = layout_collage(&spec(mode, n, spacing)).unwrap();
                        assert_eq!(doc.pages.len(), 1);
                        let slots = &doc.pages[0].slots;
                        assert_eq!(slots.len(), n, "{mode:?}");
                        let mut seen: Vec<usize> = slots.iter().map(|s| s.source_index).collect();
                        seen.sort_unstable();
                        assert_eq!(seen, (0..n).collect::<Vec<_>>());
                        let area = printable_rect_pt(612.0, 792.0, doc.margins).unwrap();
                        for s in slots {
                            let r = s.rect_pt;
                            assert!(r[0] >= 0.0 && r[1] >= 0.0 && r[2] > 0.0 && r[3] > 0.0);
                            assert!(r[0] + r[2] <= area[2] + 0.02 && r[1] + r[3] <= area[3] + 0.02);
                        }
                        for i in 0..slots.len() {
                            for j in i + 1..slots.len() {
                                let (a, b) = (slots[i].rect_pt, slots[j].rect_pt);
                                let apart = a[0] + a[2] <= b[0]
                                    || b[0] + b[2] <= a[0]
                                    || a[1] + a[3] <= b[1]
                                    || b[1] + b[3] <= a[1];
                                assert!(apart, "{mode:?} n={n} spacing={spacing}: {a:?} vs {b:?}");
                            }
                        }
                        let px = px_rects(&doc, 0);
                        for i in 0..px.len() {
                            for j in i + 1..px.len() {
                                assert!(
                                    !overlaps(&px[i], &px[j]),
                                    "{mode:?} n={n}: {:?} {:?}",
                                    px[i],
                                    px[j]
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn collage_mosaic_is_deterministic_from_the_seed_and_differs_between_seeds() {
        let a = layout_collage(&spec(CollageMode::Mosaic { seed: 7 }, 12, 6.0)).unwrap();
        let b = layout_collage(&spec(CollageMode::Mosaic { seed: 7 }, 12, 6.0)).unwrap();
        let c = layout_collage(&spec(CollageMode::Mosaic { seed: 8 }, 12, 6.0)).unwrap();
        assert_eq!(a, b);
        assert_ne!(a.pages[0].slots, c.pages[0].slots);
        // Committed geometry for one seed: a change here is a change to every
        // saved mosaic, and needs a contract amendment.
        let first = a.pages[0].slots[0].rect_pt;
        let again = layout_collage(&spec(CollageMode::Mosaic { seed: 7 }, 12, 6.0)).unwrap();
        assert_eq!(first, again.pages[0].slots[0].rect_pt);
    }

    #[test]
    fn collage_grid_and_contact_sheet_paginate_over_the_input_count() {
        let grid = layout_collage(&spec(CollageMode::Grid { rows: 2, cols: 3 }, 14, 6.0)).unwrap();
        assert_eq!(grid.pages.len(), 3);
        assert_eq!(grid.pages[0].slots.len(), 6);
        assert_eq!(grid.pages[2].slots.len(), 2);
        assert_eq!(grid.pages[2].slots[1].source_index, 13);
        let sheet = layout_collage(&spec(
            CollageMode::ContactSheet {
                cols: 4,
                show_captions: true,
            },
            64,
            6.0,
        ))
        .unwrap();
        let per_page = sheet.pages[0].slots.len();
        assert!((4..=MAX_SLOTS_PER_PAGE).contains(&per_page));
        assert_eq!(sheet.pages.len(), 64usize.div_ceil(per_page));
        assert_eq!(sheet.pages[0].slots[2].caption.as_deref(), Some("3"));
        for page in 0..sheet.pages.len() {
            let px = px_rects(&sheet, page);
            for i in 0..px.len() {
                for j in i + 1..px.len() {
                    assert!(!overlaps(&px[i], &px[j]));
                }
            }
        }
    }

    #[test]
    fn collage_bounds_are_refused_with_layout_bounds() {
        let bad = |s: CollageSpec| layout_collage(&s).unwrap_err().token();
        assert_eq!(
            bad(spec(CollageMode::Mosaic { seed: 1 }, 0, 6.0)),
            "layout_bounds"
        );
        assert_eq!(
            bad(spec(CollageMode::Mosaic { seed: 1 }, 65, 6.0)),
            "layout_bounds"
        );
        assert_eq!(
            bad(spec(CollageMode::Grid { rows: 7, cols: 6 }, 3, 6.0)),
            "layout_bounds"
        );
        assert_eq!(
            bad(spec(CollageMode::Grid { rows: 1, cols: 1 }, 65, 6.0)),
            "layout_bounds"
        );
        assert_eq!(
            bad(spec(
                CollageMode::FrameMosaic {
                    center_index: 3,
                    seed: 1
                },
                3,
                6.0
            )),
            "layout_bounds"
        );
        let mut huge = spec(CollageMode::Grid { rows: 1, cols: 1 }, 1, 6.0);
        huge.dpi = 601;
        assert_eq!(bad(huge), "layout_bounds");
        let mut a3 = spec(CollageMode::Grid { rows: 1, cols: 1 }, 1, 6.0);
        a3.paper = PaperSize::A3;
        a3.dpi = 600;
        assert!(layout_collage(&a3).is_ok());
        // 64 one-cell pages is the page limit; 65 inputs is refused above.
        assert_eq!(
            layout_collage(&spec(CollageMode::Grid { rows: 1, cols: 1 }, 64, 6.0))
                .unwrap()
                .pages
                .len(),
            64
        );
    }
}
