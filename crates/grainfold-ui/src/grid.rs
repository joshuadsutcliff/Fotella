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
        (col as f32 * (self.cell + self.gap), row as f32 * self.row_height())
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
    pub fn scroll_to_reveal(&self, width: f32, index: usize, scroll_y: f32, viewport_h: f32) -> f32 {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(cell: f32) -> GridSpec {
        GridSpec { item_count: 50_000, cell, gap: 8.0, caption: 16.0 }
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
        let g = GridSpec { item_count: 25, ..spec(100.0) };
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
        assert_eq!(g.item_at(w, 10.0, 5.0 * 124.0 + 1.0), None, "past last item");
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
