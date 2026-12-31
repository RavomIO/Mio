//! Fixed-capacity, zero-heap flow wrap layout engine.
//!
//! Places variable-width items (such as filter chips or tags) left-to-right (or reversed)
//! into rows inside a bounding [`IRect`], wrapping to the next row when an item does not
//! fit the remaining main-axis width.

use crate::IRect;

/// Main-axis alignment within a wrapped row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum WrapAlign {
    /// Pack items against the start edge.
    #[default]
    Start,
    /// Center items within the container width.
    Center,
    /// Pack items against the end edge.
    End,
    /// Distribute free space evenly between adjacent items in the row.
    SpaceBetween,
}

/// Main-axis item ordering direction within each row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum WrapDirection {
    /// Left-to-right placement starting from `container.x0`.
    #[default]
    Forward,
    /// Right-to-left placement starting from `container.x1`.
    Reverse,
}

/// Policy for an item whose natural width exceeds the container width.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum OversizePolicy {
    /// Clamp the placed width to the container width so it never overflows.
    #[default]
    Clamp,
    /// Keep the item's natural width on its own row.
    AllowOverflow,
}

/// Configuration for [`FlowWrap`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct WrapConfig {
    /// Outer container bounds.
    pub container: IRect,
    /// Horizontal gap between adjacent items in the same row.
    pub spacing: i32,
    /// Vertical gap between consecutive rows.
    pub run_spacing: i32,
    /// Alignment applied to non-final rows.
    pub align: WrapAlign,
    /// Alignment applied to the final row.
    pub last_row_align: WrapAlign,
    /// Direction in which items are placed within each row.
    pub direction: WrapDirection,
    /// Handling rule for items wider than `container.width()`.
    pub oversize: OversizePolicy,
}

impl WrapConfig {
    /// Creates a default wrap configuration for `container`.
    #[inline]
    pub const fn new(container: IRect) -> Self {
        Self {
            container,
            spacing: 4,
            run_spacing: 4,
            align: WrapAlign::Start,
            last_row_align: WrapAlign::Start,
            direction: WrapDirection::Forward,
            oversize: OversizePolicy::Clamp,
        }
    }
}

/// Measured size of an item to be placed by [`FlowWrap`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct WrapItem {
    pub width: i32,
    pub height: i32,
}

impl WrapItem {
    #[inline]
    pub const fn new(width: i32, height: i32) -> Self {
        Self { width, height }
    }
}

/// Computed layout placement and hit box for a single item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct PlacedItem {
    /// Original item index (preserves logical focus order).
    pub index: usize,
    /// Zero-based row index.
    pub row: usize,
    /// Placed bounds and hit-test rectangle.
    pub rect: IRect,
}

/// Fixed-capacity flow wrap layouter.
///
/// `MAX_ROW` bounds the number of items staged for a single row without heap allocation.
pub struct FlowWrap<const MAX_ROW: usize> {
    config: WrapConfig,
    row_items: [(usize, i32, i32); MAX_ROW],
    row_len: usize,
    row_width: i32,
    row_height: i32,
    cursor_y: i32,
    row_index: usize,
}

impl<const MAX_ROW: usize> FlowWrap<MAX_ROW> {
    /// Creates a new flow wrap layouter with the given configuration.
    #[inline]
    pub const fn new(config: WrapConfig) -> Self {
        Self {
            config,
            row_items: [(0, 0, 0); MAX_ROW],
            row_len: 0,
            row_width: 0,
            row_height: 0,
            cursor_y: config.container.y0,
            row_index: 0,
        }
    }

    /// Lays out all `items` into `out`, returning the number of placed items written.
    pub fn layout(&mut self, items: &[WrapItem], out: &mut [PlacedItem]) -> usize {
        self.reset();
        let mut written = 0;
        for (index, item) in items.iter().enumerate() {
            written += self.push(index, item.width, item.height, &mut out[written..]);
            if written >= out.len() {
                return written;
            }
        }
        written += self.finish(&mut out[written..]);
        written
    }

    /// Resets the layouter back to the top of its container.
    #[inline]
    pub fn reset(&mut self) {
        self.row_len = 0;
        self.row_width = 0;
        self.row_height = 0;
        self.cursor_y = self.config.container.y0;
        self.row_index = 0;
    }

    /// Pushes one measured item into the layouter, flushing the current row to `out` if needed.
    ///
    /// Returns the number of [`PlacedItem`] entries written to `out`.
    pub fn push(&mut self, index: usize, width: i32, height: i32, out: &mut [PlacedItem]) -> usize {
        if MAX_ROW == 0 {
            return 0;
        }
        let max_w = self.config.container.width().max(0);
        let spacing = self.config.spacing.max(0);
        let raw_w = width.max(0);
        let h = height.max(0);
        let w = match self.config.oversize {
            OversizePolicy::Clamp => raw_w.min(max_w),
            OversizePolicy::AllowOverflow => raw_w,
        };

        let mut written = 0;
        if self.row_len > 0 {
            let needed = self.row_width.saturating_add(spacing).saturating_add(w);
            if needed > max_w || self.row_len >= MAX_ROW {
                written += self.flush_row(false, &mut out[written..]);
            }
        }

        let next_w = if self.row_len == 0 {
            w
        } else {
            self.row_width.saturating_add(spacing).saturating_add(w)
        };
        self.row_items[self.row_len] = (index, w, h);
        self.row_len += 1;
        self.row_width = next_w;
        if h > self.row_height {
            self.row_height = h;
        }

        if w > max_w && self.config.oversize == OversizePolicy::AllowOverflow {
            written += self.flush_row(false, &mut out[written..]);
        }

        written
    }

    /// Flushes any remaining staged items as the final row.
    ///
    /// Returns the number of [`PlacedItem`] entries written to `out`.
    pub fn finish(&mut self, out: &mut [PlacedItem]) -> usize {
        if self.row_len == 0 {
            return 0;
        }
        self.flush_row(true, out)
    }

    fn flush_row(&mut self, is_last: bool, out: &mut [PlacedItem]) -> usize {
        let count = self.row_len;
        if count == 0 {
            return 0;
        }

        let max_w = self.config.container.width().max(0);
        let spacing = self.config.spacing.max(0);
        let run_spacing = self.config.run_spacing.max(0);
        let align = if is_last {
            self.config.last_row_align
        } else {
            self.config.align
        };

        let free = (max_w - self.row_width).max(0);
        let (start_offset, extra_gap, extra_rem) = match align {
            WrapAlign::Start => (0, 0, 0),
            WrapAlign::Center => (free / 2, 0, 0),
            WrapAlign::End => (free, 0, 0),
            WrapAlign::SpaceBetween if count > 1 => {
                let gaps = (count - 1) as i32;
                (0, free / gaps, free % gaps)
            }
            WrapAlign::SpaceBetween => (0, 0, 0),
        };

        let mut offset = start_offset;
        let limit = count.min(out.len());
        for (i, slot) in out.iter_mut().take(limit).enumerate() {
            let (index, w, h) = self.row_items[i];
            let x = match self.config.direction {
                WrapDirection::Forward => self.config.container.x0.saturating_add(offset),
                WrapDirection::Reverse => self
                    .config
                    .container
                    .x1
                    .saturating_sub(offset)
                    .saturating_sub(w),
            };
            *slot = PlacedItem {
                index,
                row: self.row_index,
                rect: IRect::new(x, self.cursor_y, w, h),
            };

            let gap_bonus = if i < extra_rem as usize { 1 } else { 0 };
            offset = offset
                .saturating_add(w)
                .saturating_add(spacing)
                .saturating_add(extra_gap)
                .saturating_add(gap_bonus);
        }

        self.cursor_y = self
            .cursor_y
            .saturating_add(self.row_height)
            .saturating_add(run_spacing);
        self.row_index += 1;
        self.row_len = 0;
        self.row_width = 0;
        self.row_height = 0;

        limit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixed_ascii_cjk_and_oversize_clamp_within_bounds() {
        let container = IRect::new(10, 20, 100, 120);
        let config = WrapConfig {
            container,
            spacing: 4,
            run_spacing: 6,
            align: WrapAlign::Start,
            last_row_align: WrapAlign::Start,
            direction: WrapDirection::Forward,
            oversize: OversizePolicy::Clamp,
        };
        let items = [
            WrapItem::new(24, 16),  // e.g. "UI"
            WrapItem::new(64, 16),  // e.g. "中文字体长标签"
            WrapItem::new(140, 20), // oversize item
            WrapItem::new(32, 16),  // e.g. "OK"
        ];

        let mut wrap = FlowWrap::<8>::new(config);
        let mut placed = [PlacedItem::default(); 8];
        let n = wrap.layout(&items, &mut placed);
        assert_eq!(n, 4);

        for (i, item) in placed[..n].iter().enumerate() {
            assert_eq!(item.index, i, "focus order must match input order");
            assert!(item.rect.x0 >= container.x0);
            assert!(item.rect.x1 <= container.x1);
        }

        // Row 0: 24 + 4 + 64 = 92 <= 100
        assert_eq!(placed[0].row, 0);
        assert_eq!(placed[1].row, 0);
        // Row 1: oversize clamped to 100
        assert_eq!(placed[2].row, 1);
        assert_eq!(placed[2].rect.width(), 100);
        // Row 2: 32
        assert_eq!(placed[3].row, 2);
        assert_eq!(placed[3].rect.y0, 20 + 16 + 6 + 20 + 6);
    }

    #[test]
    fn width_plus_minus_one_pixel_changes_wrap_point_spacing_hitbox_and_focus() {
        let items = [
            WrapItem::new(30, 14),
            WrapItem::new(30, 14),
            WrapItem::new(20, 14),
        ];
        // Exact fit for row 0: 30 + 4 + 30 = 64
        let fit_cfg = WrapConfig {
            container: IRect::new(0, 0, 64, 60),
            spacing: 4,
            run_spacing: 5,
            ..WrapConfig::new(IRect::new(0, 0, 64, 60))
        };
        let mut wrap = FlowWrap::<8>::new(fit_cfg);
        let mut out_fit = [PlacedItem::default(); 4];
        assert_eq!(wrap.layout(&items, &mut out_fit), 3);
        assert_eq!((out_fit[0].row, out_fit[1].row, out_fit[2].row), (0, 0, 1));
        assert_eq!(out_fit[1].rect.x0 - out_fit[0].rect.x1, 4);
        assert!(out_fit[1].rect.contains(34, 0));
        assert!(!out_fit[0].rect.contains(30, 0));
        assert_eq!(
            (out_fit[0].index, out_fit[1].index, out_fit[2].index),
            (0, 1, 2)
        );

        // One pixel narrower: 63 -> item 1 wraps to row 1
        let narrow_cfg = WrapConfig {
            container: IRect::new(0, 0, 63, 60),
            ..fit_cfg
        };
        let mut wrap_narrow = FlowWrap::<8>::new(narrow_cfg);
        let mut out_narrow = [PlacedItem::default(); 4];
        assert_eq!(wrap_narrow.layout(&items, &mut out_narrow), 3);
        assert_eq!(
            (out_narrow[0].row, out_narrow[1].row, out_narrow[2].row),
            (0, 1, 1)
        );
        assert_eq!(out_narrow[1].rect.y0 - out_narrow[0].rect.y1, 5);
        assert!(out_narrow[1].rect.contains(0, 19));
        assert_eq!(
            (out_narrow[0].index, out_narrow[1].index, out_narrow[2].index),
            (0, 1, 2)
        );
    }

    #[test]
    fn alignment_last_row_and_reverse_direction() {
        let container = IRect::new(0, 0, 100, 80);
        let config = WrapConfig {
            container,
            spacing: 4,
            run_spacing: 4,
            align: WrapAlign::SpaceBetween,
            last_row_align: WrapAlign::End,
            direction: WrapDirection::Reverse,
            oversize: OversizePolicy::Clamp,
        };
        let items = [
            WrapItem::new(30, 12),
            WrapItem::new(40, 12),
            WrapItem::new(30, 12),
        ];
        let mut wrap = FlowWrap::<4>::new(config);
        let mut out = [PlacedItem::default(); 4];
        assert_eq!(wrap.layout(&items, &mut out), 3);

        // Row 0 reversed + SpaceBetween: item 0 at right edge (70..100), item 1 at left edge (0..40)
        assert_eq!(out[0].row, 0);
        assert_eq!(out[0].rect.x0, 70);
        assert_eq!(out[0].rect.x1, 100);
        assert_eq!(out[1].row, 0);
        assert_eq!(out[1].rect.x0, 0);
        assert_eq!(out[1].rect.x1, 40);

        // Row 1 reversed + End: free=70, start_offset=70 -> x0 = 100 - 70 - 30 = 0
        assert_eq!(out[2].row, 1);
        assert_eq!(out[2].rect.x0, 0);
        assert_eq!(out[2].rect.x1, 30);
        assert_eq!(out[2].index, 2);
    }

    #[test]
    fn max_row_capacity_forces_wrap() {
        let container = IRect::new(0, 0, 200, 80);
        let items = [
            WrapItem::new(10, 10),
            WrapItem::new(10, 10),
            WrapItem::new(10, 10),
        ];
        let mut wrap = FlowWrap::<2>::new(WrapConfig::new(container));
        let mut out = [PlacedItem::default(); 4];
        assert_eq!(wrap.layout(&items, &mut out), 3);
        assert_eq!((out[0].row, out[1].row, out[2].row), (0, 0, 1));
    }
}
