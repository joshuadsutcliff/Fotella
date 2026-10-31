//! Virtualised thumbnail grid layout.
//!
//! The grid never materialises all items. Given a viewport it answers which
//! rows intersect it, and the toolkit builds widgets for those rows only.

use std::ops::Range;

/// Geometry of a uniform thumbnail grid.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridSpec {
    pub item_count: usize,
    /// Edge of the square thumbnail cell, in logical pixels.
    pub cell: f32,
    /// Gap between cells, horizontally and vertically.
    pub gap: f32,
    /// Height reserved under each thumbnail for its caption.
    pub caption: f32,
}

impl GridSpec {
    /// Columns that fit in `width`. Always at least one.
    pub fn columns(&self, width: f32) -> usize {
        let pitch = self.cell + self.gap;
        (((width + self.gap) / pitch).floor() as usize).max(1)
    }

    pub fn row_height(&self) -> f32 {
        self.cell + self.caption + self.gap
    }

    pub fn rows(&self, width: f32) -> usize {
        self.item_count.div_ceil(self.columns(width))
    }

    pub fn content_height(&self, width: f32) -> f32 {
        self.rows(width) as f32 * self.row_height()
    }

    /// Largest valid scroll offset for a viewport of height `viewport_h`.
    pub fn max_scroll(&self, width: f32, viewport_h: f32) -> f32 {
        (self.content_height(width) - viewport_h).max(0.0)
    }

    /// Rows intersecting `[scroll_y, scroll_y + viewport_h)`, widened by
    /// `overscan` rows on each side and clamped to the grid.
    pub fn visible_rows(
        &self,
        width: f32,
        scroll_y: f32,
        viewport_h: f32,
        overscan: usize,
    ) -> Range<usize> {
        let rows = self.rows(width);
        let rh = self.row_height();
        let y = scroll_y.max(0.0);
        let first = (y / rh).floor() as usize;
        let last = ((y + viewport_h.max(0.0)) / rh).ceil() as usize;
        let start = first.saturating_sub(overscan).min(rows);
        let end = (last + overscan).min(rows);
        start..end
    }

    /// Item indices on `row`.
    pub fn row_items(&self, width: f32, row: usize) -> Range<usize> {
        let cols = self.columns(width);
        let start = (row * cols).min(self.item_count);
        start..(start + cols).min(self.item_count)
    }

    /// Scroll offset after changing the cell size from `self` to `next`, such
    /// that the item at the top of the viewport stays at the top, including
    /// its fractional position within its row. This is what makes the zoom
    /// slider feel anchored rather than jumping.
    pub fn anchored_scroll(&self, next: &GridSpec, width: f32, scroll_y: f32) -> f32 {
        let rh = self.row_height();
        let row = (scroll_y.max(0.0) / rh).floor();
        let frac = scroll_y.max(0.0) / rh - row;
        let anchor = (row as usize * self.columns(width)).min(self.item_count.saturating_sub(1));
        let next_row = anchor / next.columns(width);
        (next_row as f32 + frac) * next.row_height()
    }

    /// Top-left corner of item `index` in content coordinates.
    pub fn cell_origin(&self, width: f32, index: usize) -> (f32, f32) {
        let cols = self.columns(width);
        let (row, col) = (index / cols, index % cols);
        (
            col as f32 * (self.cell + self.gap),
            row as f32 * self.row_height(),
        )
    }

    /// Item under content point `(x, y)`, counting the thumbnail and its
    /// caption but not the gaps between cells.
    pub fn item_at(&self, width: f32, x: f32, y: f32) -> Option<usize> {
        if x < 0.0 || y < 0.0 {
            return None;
        }
        let pitch = self.cell + self.gap;
        let col = (x / pitch).floor() as usize;
        let row = (y / self.row_height()).floor() as usize;
        if col >= self.columns(width)
            || x - col as f32 * pitch >= self.cell
            || y - row as f32 * self.row_height() >= self.cell + self.caption
        {
            return None;
        }
        let index = row * self.columns(width) + col;
        (index < self.item_count).then_some(index)
    }

    /// Scroll offset that brings item `index` fully into a viewport of height
    /// `viewport_h` currently at `scroll_y`, moving as little as possible.
    pub fn scroll_to_reveal(
        &self,
        width: f32,
        index: usize,
        scroll_y: f32,
        viewport_h: f32,
    ) -> f32 {
        let (_, top) = self.cell_origin(width, index);
        let bottom = top + self.cell + self.caption;
        if top < scroll_y {
            top
        } else if bottom > scroll_y + viewport_h {
            (bottom - viewport_h).max(0.0)
        } else {
            scroll_y
        }
    }
}

/// A grid split into sections, each drawn under a header band: the
/// lightbox's folder grouping. Positions run across sections in order, so
/// section `k` holds the `lens[k]` positions after every earlier section's.
/// Each section starts a fresh row. One section with no header is exactly
/// the plain [`GridSpec`].
#[derive(Debug, Clone, PartialEq)]
pub struct Sections {
    /// Cell geometry. `item_count` is ignored; the sections own the counts.
    pub spec: GridSpec,
    /// Height of each section's header band.
    pub header: f32,
    /// Items in each section, in order. Empty sections take no space.
    pub lens: Vec<usize>,
}

/// One section placed at a width.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    pub section: usize,
    /// First position in the section.
    pub start: usize,
    pub len: usize,
    /// Top of the header band.
    pub y: f32,
    /// Top of the first thumbnail row, `y + header`.
    pub body: f32,
    /// Bottom of the last row.
    pub end: f32,
}

impl From<GridSpec> for Sections {
    fn from(spec: GridSpec) -> Sections {
        Sections {
            spec,
            header: 0.0,
            lens: vec![spec.item_count],
        }
    }
}

impl Sections {
    pub fn item_count(&self) -> usize {
        self.lens.iter().sum()
    }

    pub fn columns(&self, width: f32) -> usize {
        self.spec.columns(width)
    }

    fn section_spec(&self, len: usize) -> GridSpec {
        GridSpec {
            item_count: len,
            ..self.spec
        }
    }

    /// Every non-empty section with its geometry at `width`, top to bottom.
    pub fn placed(&self, width: f32) -> impl Iterator<Item = Placed> + '_ {
        let (mut start, mut y) = (0, 0.0);
        self.lens
            .iter()
            .enumerate()
            .filter_map(move |(section, &len)| {
                if len == 0 {
                    return None;
                }
                let body = y + self.header;
                let end = body + self.section_spec(len).content_height(width);
                let p = Placed {
                    section,
                    start,
                    len,
                    y,
                    body,
                    end,
                };
                (start, y) = (start + len, end);
                Some(p)
            })
    }

    fn containing(&self, width: f32, pos: usize) -> Option<Placed> {
        self.placed(width)
            .find(|p| (p.start..p.start + p.len).contains(&pos))
    }

    pub fn content_height(&self, width: f32) -> f32 {
        self.placed(width).last().map_or(0.0, |p| p.end)
    }

    /// Where section `section`'s header starts at `width`: scrolled there,
    /// the header sits at the top of the view. `None` if it is empty.
    pub fn section_top(&self, width: f32, section: usize) -> Option<f32> {
        self.placed(width)
            .find(|p| p.section == section)
            .map(|p| p.y)
    }

    /// Positions on rows intersecting `[scroll_y, scroll_y + viewport_h)`,
    /// widened by `overscan` rows each side within every section it touches.
    pub fn visible_items(
        &self,
        width: f32,
        scroll_y: f32,
        viewport_h: f32,
        overscan: usize,
    ) -> Range<usize> {
        let pad = overscan as f32 * self.spec.row_height();
        let (lo, hi) = (scroll_y - pad, scroll_y + viewport_h + pad);
        let mut out: Option<Range<usize>> = None;
        for p in self.placed(width).filter(|p| p.end > lo && p.body < hi) {
            let g = self.section_spec(p.len);
            let rows = g.visible_rows(width, scroll_y - p.body, viewport_h, overscan);
            if rows.is_empty() {
                continue;
            }
            let r = p.start + g.row_items(width, rows.start).start
                ..p.start + g.row_items(width, rows.end - 1).end;
            out = Some(out.map_or(r.clone(), |o| o.start.min(r.start)..o.end.max(r.end)));
        }
        out.unwrap_or(0..0)
    }

    /// Headers whose band intersects the viewport.
    pub fn visible_headers(
        &self,
        width: f32,
        scroll_y: f32,
        viewport_h: f32,
    ) -> impl Iterator<Item = Placed> + '_ {
        self.placed(width)
            .filter(move |p| p.body > scroll_y && p.y < scroll_y + viewport_h)
    }

    /// Top-left corner of the cell at `pos`, in content coordinates.
    pub fn cell_origin(&self, width: f32, pos: usize) -> (f32, f32) {
        match self.containing(width, pos) {
            Some(p) => {
                let (x, y) = self.section_spec(p.len).cell_origin(width, pos - p.start);
                (x, p.body + y)
            }
            None => (0.0, self.content_height(width)),
        }
    }

    /// The section whose header band is under content height `y`, if any.
    pub fn header_at(&self, width: f32, y: f32) -> Option<usize> {
        self.placed(width)
            .find(|p| y >= p.y && y < p.body)
            .map(|p| p.section)
    }

    /// Position under content point `(x, y)`, or `None` over a header or gap.
    pub fn item_at(&self, width: f32, x: f32, y: f32) -> Option<usize> {
        let p = self.placed(width).find(|p| y >= p.body && y < p.end)?;
        self.section_spec(p.len)
            .item_at(width, x, y - p.body)
            .map(|i| p.start + i)
    }

    /// Scroll offset that brings `pos` fully into view, moving as little as
    /// possible. A cell on a section's first row brings its header too.
    pub fn scroll_to_reveal(&self, width: f32, pos: usize, scroll_y: f32, viewport_h: f32) -> f32 {
        let (_, mut top) = self.cell_origin(width, pos);
        let bottom = top + self.spec.cell + self.spec.caption;
        if let Some(p) = self.containing(width, pos) {
            if pos - p.start < self.columns(width) {
                top = p.y;
            }
        }
        if top < scroll_y {
            top
        } else if bottom > scroll_y + viewport_h {
            (bottom - viewport_h).max(0.0)
        } else {
            scroll_y
        }
    }

    /// Scroll offset after a zoom from `self` to `next` that keeps the item at
    /// the top of the viewport at the top, at the same fraction of its row.
    pub fn anchored_scroll(&self, next: &Sections, width: f32, scroll_y: f32) -> f32 {
        let anchor = self.visible_items(width, scroll_y, 1.0, 0).start;
        if self.item_count() == 0 {
            return 0.0;
        }
        let (_, y) = self.cell_origin(width, anchor);
        let frac = (scroll_y - y) / self.spec.row_height();
        let (_, ny) = next.cell_origin(width, anchor);
        (ny + frac * next.spec.row_height()).max(0.0)
    }

    /// The position one row up or down from `pos`, keeping its column where
    /// the next row is long enough, crossing into the neighbouring section at
    /// a section's edge, and staying put at either end of the grid.
    pub fn vertical(&self, width: f32, pos: usize, down: bool) -> usize {
        let cols = self.columns(width);
        let placed: Vec<Placed> = self.placed(width).collect();
        let Some(k) = placed
            .iter()
            .position(|p| (p.start..p.start + p.len).contains(&pos))
        else {
            return pos;
        };
        let p = placed[k];
        let (i, col) = (pos - p.start, (pos - p.start) % cols);
        if down {
            if i / cols + 1 < p.len.div_ceil(cols) {
                p.start + (i + cols).min(p.len - 1)
            } else {
                placed
                    .get(k + 1)
                    .map_or(pos, |n| n.start + col.min(n.len - 1))
            }
        } else if i >= cols {
            pos - cols
        } else {
            placed.get(k.wrapping_sub(1)).map_or(pos, |n| {
                let last_row = (n.len - 1) / cols * cols;
                n.start + (last_row + col).min(n.len - 1)
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_section_top_is_its_header_and_an_empty_section_has_none() {
        let s = sections(&[5, 0, 3]);
        let w = 500.0;
        assert_eq!(s.section_top(w, 0), Some(0.0));
        assert_eq!(s.section_top(w, 1), None);
        let third = s.placed(w).last().unwrap();
        assert_eq!(s.section_top(w, 2), Some(third.y));
        assert!(third.y > 0.0 && third.y < s.content_height(w));
    }

    fn sections(lens: &[usize]) -> Sections {
        Sections {
            spec: GridSpec {
                item_count: 0,
                cell: 100.0,
                gap: 8.0,
                caption: 16.0,
            },
            header: 30.0,
            lens: lens.to_vec(),
        }
    }

    #[test]
    fn sections_stack_headers_and_rows() {
        let s = sections(&[7, 0, 3]);
        let w = 540.0; // 5 columns
        let placed: Vec<Placed> = s.placed(w).collect();
        assert_eq!(placed.len(), 2, "the empty section takes no space");
        assert_eq!(
            (placed[0].y, placed[0].body, placed[0].end),
            (0.0, 30.0, 30.0 + 2.0 * 124.0)
        );
        assert_eq!(
            (placed[1].section, placed[1].start, placed[1].y),
            (2, 7, 278.0)
        );
        assert_eq!(s.content_height(w), 278.0 + 30.0 + 124.0);
        assert_eq!(s.item_count(), 10);
    }

    #[test]
    fn section_item_at_inverts_cell_origin_and_misses_headers() {
        let s = sections(&[7, 3]);
        let w = 540.0;
        for pos in 0..10 {
            let (x, y) = s.cell_origin(w, pos);
            assert_eq!(s.item_at(w, x + 1.0, y + 1.0), Some(pos), "pos {pos}");
        }
        assert_eq!(
            s.cell_origin(w, 7),
            (0.0, 308.0),
            "a section starts a fresh row under its header"
        );
        assert_eq!(s.item_at(w, 10.0, 5.0), None, "first header");
        assert_eq!(s.item_at(w, 10.0, 290.0), None, "second header");
        assert_eq!(s.item_at(w, 300.0, 200.0), None, "past the short last row");
    }

    /// A9: a right press on a folder's header band finds that folder's
    /// section, and a press on a thumbnail row finds no header.
    #[test]
    fn header_at_finds_the_band_under_a_point_and_nothing_on_rows() {
        let s = sections(&[7, 0, 3]);
        let w = 540.0;
        assert_eq!(s.header_at(w, 0.0), Some(0));
        assert_eq!(s.header_at(w, 29.0), Some(0));
        assert_eq!(s.header_at(w, 30.0), None, "the first thumbnail row");
        assert_eq!(s.header_at(w, 200.0), None);
        assert_eq!(
            s.header_at(w, 290.0),
            Some(2),
            "the empty section is skipped"
        );
        assert_eq!(s.header_at(w, 400.0), None);
    }

    #[test]
    fn visible_items_span_sections() {
        let s = sections(&[7, 3]);
        let w = 540.0;
        assert_eq!(s.visible_items(w, 0.0, 100.0, 0), 0..5);
        assert_eq!(s.visible_items(w, 200.0, 200.0, 0), 5..10);
        assert_eq!(s.visible_items(w, 1e6, 100.0, 0), 0..0);
        assert_eq!(s.visible_headers(w, 0.0, 300.0).count(), 2);
        assert_eq!(s.visible_headers(w, 100.0, 50.0).count(), 0);
    }

    #[test]
    fn vertical_moves_cross_sections_and_clamp() {
        let s = sections(&[7, 3]);
        let w = 540.0;
        assert_eq!(s.vertical(w, 1, true), 6);
        assert_eq!(
            s.vertical(w, 4, true),
            6,
            "short next row clamps to its last item"
        );
        assert_eq!(
            s.vertical(w, 6, true),
            8,
            "last row steps into the next section, same column"
        );
        assert_eq!(s.vertical(w, 9, true), 9, "bottom of the grid stays put");
        assert_eq!(
            s.vertical(w, 8, false),
            6,
            "first row steps up into the previous section's last row"
        );
        assert_eq!(s.vertical(w, 9, false), 6);
        assert_eq!(s.vertical(w, 2, false), 2);
    }

    #[test]
    fn one_headerless_section_matches_the_plain_grid() {
        let g = GridSpec {
            item_count: 25,
            cell: 100.0,
            gap: 8.0,
            caption: 16.0,
        };
        let s = Sections::from(g);
        let w = 540.0;
        assert_eq!(s.content_height(w), g.content_height(w));
        for i in 0..25 {
            assert_eq!(s.cell_origin(w, i), g.cell_origin(w, i));
        }
        assert_eq!(
            s.scroll_to_reveal(w, 20, 0.0, 300.0),
            g.scroll_to_reveal(w, 20, 0.0, 300.0)
        );
        let big = Sections::from(GridSpec { cell: 200.0, ..g });
        let y = s.anchored_scroll(&big, w, 3.0 * g.row_height());
        assert!(big.visible_items(w, y, 1.0, 0).contains(&15));
    }

    fn spec(cell: f32) -> GridSpec {
        GridSpec {
            item_count: 50_000,
            cell,
            gap: 8.0,
            caption: 16.0,
        }
    }

    #[test]
    fn columns_fit_width() {
        let g = spec(128.0);
        // 10 cells + 9 gaps = 1352
        assert_eq!(g.columns(1352.0), 10);
        assert_eq!(g.columns(1351.0), 9);
        assert_eq!(g.columns(10.0), 1);
    }

    #[test]
    fn rows_cover_all_items() {
        let g = spec(128.0);
        let cols = g.columns(2400.0);
        assert_eq!(g.rows(2400.0), 50_000usize.div_ceil(cols));
        let last = g.row_items(2400.0, g.rows(2400.0) - 1);
        assert_eq!(last.end, 50_000);
        assert!(!last.is_empty());
    }

    #[test]
    fn visible_rows_are_bounded_by_viewport_not_item_count() {
        let g = spec(64.0);
        let r = g.visible_rows(2400.0, 100_000.0, 1300.0, 1);
        // 1300 / 88 = 14.8 rows, plus partial row and overscan.
        assert!(r.len() <= 18, "{r:?}");
        assert_eq!(r.start, (100_000.0 / g.row_height()).floor() as usize - 1);
    }

    #[test]
    fn visible_rows_clamp_at_ends() {
        let g = spec(128.0);
        assert_eq!(g.visible_rows(2400.0, 0.0, 1300.0, 2).start, 0);
        let r = g.visible_rows(2400.0, 1e9, 1300.0, 2);
        assert_eq!(r.end, g.rows(2400.0));
        assert!(r.is_empty());
        let r = g.visible_rows(2400.0, g.max_scroll(2400.0, 1300.0), 1300.0, 2);
        assert_eq!(r.end, g.rows(2400.0));
        assert!(!r.is_empty());
    }

    #[test]
    fn zoom_keeps_top_item_anchored() {
        let small = spec(64.0);
        let big = spec(256.0);
        let w = 2400.0;
        let row = 300;
        let y = row as f32 * small.row_height();
        let anchor = row * small.columns(w);
        let y2 = small.anchored_scroll(&big, w, y);
        let top_row = big.visible_rows(w, y2, 1.0, 0).start;
        assert!(big.row_items(w, top_row).contains(&anchor));
        // and back again lands on the row holding the same item
        let y3 = big.anchored_scroll(&small, w, y2);
        let back = small.visible_rows(w, y3, 1.0, 0).start;
        assert!(small.row_items(w, back).start <= anchor);
    }

    #[test]
    fn item_at_inverts_cell_origin_and_misses_gaps() {
        let g = GridSpec {
            item_count: 25,
            ..spec(100.0)
        };
        let w = 540.0; // 5 columns of 100 + 4 gaps of 8 = 532
        assert_eq!(g.columns(w), 5);
        for i in 0..25 {
            let (x, y) = g.cell_origin(w, i);
            assert_eq!(g.item_at(w, x + 1.0, y + 1.0), Some(i));
            assert_eq!(g.item_at(w, x + 99.0, y + 115.0), Some(i));
        }
        assert_eq!(g.item_at(w, 103.0, 10.0), None, "horizontal gap");
        assert_eq!(g.item_at(w, 10.0, 119.0), None, "vertical gap");
        assert_eq!(g.item_at(w, 535.0, 10.0), None, "past last column");
        assert_eq!(
            g.item_at(w, 10.0, 5.0 * 124.0 + 1.0),
            None,
            "past last item"
        );
        assert_eq!(g.item_at(w, -1.0, 10.0), None);
    }

    #[test]
    fn scroll_to_reveal_moves_minimally() {
        let g = spec(100.0);
        let w = 540.0;
        let rh = g.row_height();
        // Already visible: unchanged.
        assert_eq!(g.scroll_to_reveal(w, 5, 0.0, 500.0), 0.0);
        // Above the viewport: its row becomes the top.
        assert_eq!(g.scroll_to_reveal(w, 0, 300.0, 500.0), 0.0);
        // Below: its bottom edge becomes the viewport bottom.
        let y = g.scroll_to_reveal(w, 50, 0.0, 500.0);
        assert_eq!(y, 10.0 * rh + 116.0 - 500.0);
    }
}
