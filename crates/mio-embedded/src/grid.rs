//! Fixed-column, zero-heap grid layout with column spanning and deterministic remainder distribution.
//!
//! When the available width minus fixed inter-column gaps is not evenly divisible by the column
//! count, the remainder pixels are distributed strictly **left-to-right**: columns `0..rem` each
//! receive `base + 1` pixels, and columns `rem..cols` receive `base` pixels.
//!
//! This keeps column widths and gaps summing exactly to the available width (whenever
//! `avail_w >= (cols - 1) * col_gap`), and guarantees identical output across repeated layouts.

use crate::IRect;

/// Configuration for a fixed-column grid layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct GridConfig {
    /// Number of columns (values `< 1` are treated as `1`).
    pub cols: usize,
    /// Fixed horizontal gap between adjacent columns in pixels (values `< 0` are treated as `0`).
    pub col_gap: i32,
    /// Fixed vertical gap between adjacent rows in pixels (values `< 0` are treated as `0`).
    pub row_gap: i32,
    /// Height of each row in pixels (values `< 0` are treated as `0`).
    pub row_height: i32,
}

impl GridConfig {
    /// Creates a new grid configuration.
    #[inline]
    pub const fn new(cols: usize, col_gap: i32, row_gap: i32, row_height: i32) -> Self {
        Self {
            cols,
            col_gap,
            row_gap,
            row_height,
        }
    }

    #[inline]
    const fn effective_cols(self) -> usize {
        if self.cols < 1 { 1 } else { self.cols }
    }

    #[inline]
    const fn effective_col_gap(self) -> i32 {
        if self.col_gap < 0 { 0 } else { self.col_gap }
    }

    #[inline]
    const fn effective_row_gap(self) -> i32 {
        if self.row_gap < 0 { 0 } else { self.row_gap }
    }

    #[inline]
    const fn effective_row_height(self) -> i32 {
        if self.row_height < 0 { 0 } else { self.row_height }
    }
}

/// A single item placed into a [`GridConfig`] layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct GridItem {
    /// Number of columns this item spans (`0` is treated as `1`; values `> cols` clamp to `cols`).
    pub col_span: usize,
}

impl GridItem {
    /// Creates a single-column item.
    #[inline]
    pub const fn single() -> Self {
        Self { col_span: 1 }
    }

    /// Creates an item spanning `col_span` columns.
    #[inline]
    pub const fn span(col_span: usize) -> Self {
        Self { col_span }
    }
}

/// Summary returned by [`layout_grid`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct GridLayoutResult {
    /// Effective number of columns (`>= 1`).
    pub cols: usize,
    /// Number of rows occupied by placed items (`0` when no items are placed).
    pub rows: usize,
    /// Total height consumed by placed rows including inter-row gaps.
    pub total_height: i32,
}

/// Computes `(base_width, remainder)` for distributing `avail_w` across `cols` columns with
/// fixed `col_gap` spacing.
#[inline]
fn column_metrics(avail_w: i32, cols: usize, col_gap: i32) -> (i32, usize) {
    let cols_i32 = cols.min(i32::MAX as usize) as i32;
    let total_gap = col_gap.saturating_mul(cols_i32.saturating_sub(1));
    let content_w = avail_w.saturating_sub(total_gap).max(0);
    let base = content_w / cols_i32;
    let rem = (content_w % cols_i32) as usize;
    (base, rem)
}

/// Returns the width of column `col` (0-indexed) using left-to-right remainder distribution.
///
/// Returns `0` if `col >= cols.max(1)`.
#[inline]
pub fn grid_column_width(avail_w: i32, cols: usize, col_gap: i32, col: usize) -> i32 {
    let cols = cols.max(1);
    if col >= cols {
        return 0;
    }
    let col_gap = col_gap.max(0);
    let (base, rem) = column_metrics(avail_w.max(0), cols, col_gap);
    if col < rem { base.saturating_add(1) } else { base }
}

/// Returns the left `x` coordinate of column `col` (0-indexed).
#[inline]
pub fn grid_column_x(origin_x: i32, avail_w: i32, cols: usize, col_gap: i32, col: usize) -> i32 {
    let cols = cols.max(1);
    let col_gap = col_gap.max(0);
    let (base, rem) = column_metrics(avail_w.max(0), cols, col_gap);
    let clamped_col = col.min(cols);
    let extra = clamped_col.min(rem) as i32;
    let col_i32 = clamped_col as i32;
    origin_x
        .saturating_add(base.saturating_mul(col_i32))
        .saturating_add(extra)
        .saturating_add(col_gap.saturating_mul(col_i32))
}

/// Places `items` into `out` within `bounds` according to `config`.
///
/// Writes `items.len().min(out.len())` rectangles. Items that do not fit in the remaining
/// columns of the current row wrap cleanly to the start of the next row.
pub fn layout_grid(
    bounds: IRect,
    config: GridConfig,
    items: &[GridItem],
    out: &mut [IRect],
) -> GridLayoutResult {
    let cols = config.effective_cols();
    let col_gap = config.effective_col_gap();
    let row_gap = config.effective_row_gap();
    let row_height = config.effective_row_height();
    let avail_w = bounds.width().max(0);
    let (base, rem) = column_metrics(avail_w, cols, col_gap);

    let count = items.len().min(out.len());
    if count == 0 {
        return GridLayoutResult {
            cols,
            rows: 0,
            total_height: 0,
        };
    }

    let mut cur_col: usize = 0;
    let mut cur_row: usize = 0;

    for i in 0..count {
        let span = items[i].col_span.clamp(1, cols);
        if cur_col > 0 && cur_col + span > cols {
            cur_row += 1;
            cur_col = 0;
        }

        let col_i32 = cur_col as i32;
        let span_i32 = span as i32;
        let extra_before = cur_col.min(rem) as i32;
        let extra_in_span = (cur_col + span).min(rem).saturating_sub(cur_col) as i32;

        let x = bounds
            .x0
            .saturating_add(base.saturating_mul(col_i32))
            .saturating_add(extra_before)
            .saturating_add(col_gap.saturating_mul(col_i32));
        let w = base
            .saturating_mul(span_i32)
            .saturating_add(extra_in_span)
            .saturating_add(col_gap.saturating_mul(span_i32.saturating_sub(1)));
        let y = bounds
            .y0
            .saturating_add((cur_row as i32).saturating_mul(row_height.saturating_add(row_gap)));

        out[i] = IRect::new(x, y, w, row_height);
        cur_col += span;
    }

    let rows = cur_row + 1;
    let total_height = (rows as i32)
        .saturating_mul(row_height)
        .saturating_add((rows.saturating_sub(1) as i32).saturating_mul(row_gap));

    GridLayoutResult {
        cols,
        rows,
        total_height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remainder_distributes_left_to_right_and_sums_exactly() {
        // 100px across 3 cols with 4px gap: gaps = 8, content = 92 -> base = 30, rem = 2
        // Expected column widths: 31, 31, 30
        let avail_w = 100;
        let cols = 3;
        let gap = 4;
        let w0 = grid_column_width(avail_w, cols, gap, 0);
        let w1 = grid_column_width(avail_w, cols, gap, 1);
        let w2 = grid_column_width(avail_w, cols, gap, 2);
        assert_eq!((w0, w1, w2), (31, 31, 30));
        assert_eq!(w0 + w1 + w2 + (cols as i32 - 1) * gap, avail_w);
    }

    #[test]
    fn mixed_single_and_spanning_items_wrap_cleanly() {
        let bounds = IRect::new(10, 20, 100, 200);
        let cfg = GridConfig::new(3, 4, 6, 24);
        let items = [
            GridItem::single(),
            GridItem::span(2),
            GridItem::span(2),
            GridItem::single(),
            GridItem::span(3),
        ];
        let mut out = [IRect::EMPTY; 5];
        let res = layout_grid(bounds, cfg, &items, &mut out);

        assert_eq!(res.cols, 3);
        assert_eq!(res.rows, 3);
        assert_eq!(res.total_height, 3 * 24 + 2 * 6);

        // Row 0: [31] + 4 + [31+4+30=65] = 100
        assert_eq!(out[0], IRect::new(10, 20, 31, 24));
        assert_eq!(out[1], IRect::new(10 + 31 + 4, 20, 65, 24));
        // Row 1: [31+4+31=66] + 4 + [30] = 100
        assert_eq!(out[2], IRect::new(10, 20 + 30, 66, 24));
        assert_eq!(out[3], IRect::new(10 + 66 + 4, 20 + 30, 30, 24));
        // Row 2: full span [100]
        assert_eq!(out[4], IRect::new(10, 20 + 60, 100, 24));
    }

    #[test]
    fn empty_items_produce_zero_rows_and_height() {
        let bounds = IRect::new(0, 0, 128, 64);
        let cfg = GridConfig::new(4, 2, 2, 16);
        let mut out = [];
        let res = layout_grid(bounds, cfg, &[], &mut out);
        assert_eq!(
            res,
            GridLayoutResult {
                cols: 4,
                rows: 0,
                total_height: 0,
            }
        );
    }

    #[test]
    fn narrow_screen_clamps_widths_without_negative_or_panic() {
        // Available width (5) < total gaps ((3 - 1) * 4 = 8)
        let bounds = IRect::new(0, 0, 5, 64);
        let cfg = GridConfig::new(3, 4, 2, 10);
        let items = [GridItem::single(), GridItem::span(5), GridItem::span(0)];
        let mut out = [IRect::EMPTY; 3];
        let res = layout_grid(bounds, cfg, &items, &mut out);

        assert_eq!(res.cols, 3);
        assert_eq!(res.rows, 3);
        for r in out {
            assert!(r.width() >= 0);
            assert_eq!(r.height(), 10);
        }
    }

    #[test]
    fn wide_screen_and_rotation_preserve_constraints_and_determinism() {
        let portrait = IRect::new(0, 0, 240, 320);
        let landscape = IRect::new(0, 0, 320, 240);
        let cfg = GridConfig::new(4, 8, 8, 40);
        let items = [
            GridItem::span(2),
            GridItem::single(),
            GridItem::single(),
            GridItem::span(3),
            GridItem::single(),
        ];
        let mut out_p1 = [IRect::EMPTY; 5];
        let mut out_p2 = [IRect::EMPTY; 5];
        let mut out_l = [IRect::EMPTY; 5];

        let res_p1 = layout_grid(portrait, cfg, &items, &mut out_p1);
        let res_p2 = layout_grid(portrait, cfg, &items, &mut out_p2);
        let res_l = layout_grid(landscape, cfg, &items, &mut out_l);

        assert_eq!(res_p1, res_p2);
        assert_eq!(out_p1, out_p2);
        assert_eq!(res_p1.rows, 2);
        assert_eq!(res_l.rows, 2);

        // Portrait row 0 sum == 240; Landscape row 0 sum == 320
        assert_eq!(out_p1[0].width() + out_p1[1].width() + out_p1[2].width() + 2 * 8, 240);
        assert_eq!(out_l[0].width() + out_l[1].width() + out_l[2].width() + 2 * 8, 320);
        // Row 1 sum == full width
        assert_eq!(out_p1[3].width() + out_p1[4].width() + 8, 240);
        assert_eq!(out_l[3].width() + out_l[4].width() + 8, 320);
    }
}
