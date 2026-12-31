//! Row-level collection change protocol for virtualized list/table views.
//!
//! Inspired by Slint's `ModelNotify`, this module tracks structural model changes
//! (`RowsAdded`, `RowsRemoved`, `RowChanged`, `Reset`) and updates the visible
//! viewport range, anchor index, and dirty row range without heap allocation.

/// Structural or per-row change reported by a list/table model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ModelChange {
    /// `count` consecutive rows were inserted starting at `start`.
    RowsAdded { start: usize, count: usize },
    /// `count` consecutive rows were removed starting at `start`.
    RowsRemoved { start: usize, count: usize },
    /// The contents of a single existing row changed in place.
    RowChanged { row: usize },
    /// Full model reset; consumers must rebuild their visible window.
    Reset,
}

/// Currently visible row window and optional anchor (e.g. selected/focused row).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct VisibleRange {
    /// Inclusive index of the first visible row.
    pub start: usize,
    /// Number of visible rows (bounded by viewport length and total rows).
    pub len: usize,
    /// Optional anchor row index kept aligned across insertions and deletions.
    pub anchor: Option<usize>,
}

impl VisibleRange {
    /// Exclusive end index of the visible window.
    #[inline]
    pub const fn end(self) -> usize {
        self.start.saturating_add(self.len)
    }

    /// Returns `true` when `row` lies inside `[start, end)`.
    #[inline]
    pub const fn contains(self, row: usize) -> bool {
        row >= self.start && row < self.end()
    }
}

/// Minimal set of rows that must be re-read after applying one or more [`ModelChange`]s.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum DirtyRows {
    /// No visible rows need re-reading.
    #[default]
    None,
    /// Only rows in `[start, end)` need re-reading.
    Range { start: usize, end: usize },
    /// Out-of-bounds notification or explicit reset; rebuild the whole visible window.
    Reset,
}

impl DirtyRows {
    /// Merges a half-open range `[start, end)` into `self`.
    pub fn mark_range(&mut self, start: usize, end: usize) {
        if start >= end {
            return;
        }
        match self {
            Self::None => *self = Self::Range { start, end },
            Self::Range {
                start: cur_start,
                end: cur_end,
            } => {
                *cur_start = (*cur_start).min(start);
                *cur_end = (*cur_end).max(end);
            }
            Self::Reset => {}
        }
    }

    /// Returns the number of rows covered by this dirty state, if bounded.
    #[inline]
    pub const fn count(self) -> Option<usize> {
        match self {
            Self::None => Some(0),
            Self::Range { start, end } => Some(end.saturating_sub(start)),
            Self::Reset => None,
        }
    }
}

/// Tracks total row count, visible window, anchor, and dirty rows across model updates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ModelTracker {
    total_rows: usize,
    viewport_len: usize,
    visible: VisibleRange,
    dirty: DirtyRows,
}

impl ModelTracker {
    /// Creates a new tracker clamped to `total_rows`.
    pub fn new(total_rows: usize, start: usize, viewport_len: usize, anchor: Option<usize>) -> Self {
        let max_start = total_rows.saturating_sub(viewport_len);
        let clamped_start = start.min(max_start);
        let len = viewport_len.min(total_rows.saturating_sub(clamped_start));
        let clamped_anchor = anchor.and_then(|a| (a < total_rows).then_some(a));
        Self {
            total_rows,
            viewport_len,
            visible: VisibleRange {
                start: clamped_start,
                len,
                anchor: clamped_anchor,
            },
            dirty: DirtyRows::None,
        }
    }

    /// Current total number of rows in the model.
    #[inline]
    pub const fn total_rows(&self) -> usize {
        self.total_rows
    }

    /// Current visible window and anchor.
    #[inline]
    pub const fn visible(&self) -> VisibleRange {
        self.visible
    }

    /// Accumulated dirty rows since the last [`Self::take_dirty`].
    #[inline]
    pub const fn dirty(&self) -> DirtyRows {
        self.dirty
    }

    /// Returns the accumulated dirty rows and clears the tracker back to [`DirtyRows::None`].
    pub fn take_dirty(&mut self) -> DirtyRows {
        let d = self.dirty;
        self.dirty = DirtyRows::None;
        d
    }

    /// Updates the viewport position and size, clamping to `total_rows`.
    pub fn set_viewport(&mut self, start: usize, viewport_len: usize) {
        self.viewport_len = viewport_len;
        let max_start = self.total_rows.saturating_sub(viewport_len);
        let clamped_start = start.min(max_start);
        let len = viewport_len.min(self.total_rows.saturating_sub(clamped_start));
        if clamped_start != self.visible.start || len != self.visible.len {
            self.visible.start = clamped_start;
            self.visible.len = len;
            self.dirty.mark_range(clamped_start, clamped_start.saturating_add(len));
        }
    }

    /// Applies a single [`ModelChange`] to the tracked state.
    ///
    /// Out-of-bounds indices or arithmetic overflow fall back to [`DirtyRows::Reset`].
    pub fn apply(&mut self, change: ModelChange) {
        match change {
            ModelChange::Reset => {
                self.dirty = DirtyRows::Reset;
            }
            ModelChange::RowChanged { row } => {
                if row >= self.total_rows {
                    self.dirty = DirtyRows::Reset;
                    return;
                }
                if self.visible.contains(row) {
                    self.dirty.mark_range(row, row.saturating_add(1));
                }
            }
            ModelChange::RowsAdded { start, count } => {
                if count == 0 {
                    return;
                }
                if start > self.total_rows {
                    self.dirty = DirtyRows::Reset;
                    return;
                }
                let Some(new_total) = self.total_rows.checked_add(count) else {
                    self.dirty = DirtyRows::Reset;
                    return;
                };
                self.total_rows = new_total;

                if let Some(a) = self.visible.anchor
                    && a >= start
                {
                    self.visible.anchor = Some(a.saturating_add(count));
                }

                let old_end = self.visible.end();
                if start < self.visible.start {
                    self.visible.start = self.visible.start.saturating_add(count);
                    self.visible.len = self
                        .viewport_len
                        .min(self.total_rows.saturating_sub(self.visible.start));
                } else if start < old_end || self.visible.len < self.viewport_len {
                    self.visible.len = self
                        .viewport_len
                        .min(self.total_rows.saturating_sub(self.visible.start));
                    let dirty_start = start.max(self.visible.start);
                    self.dirty.mark_range(dirty_start, self.visible.end());
                }
            }
            ModelChange::RowsRemoved { start, count } => {
                if count == 0 {
                    return;
                }
                let Some(rem_end) = start.checked_add(count) else {
                    self.dirty = DirtyRows::Reset;
                    return;
                };
                if rem_end > self.total_rows {
                    self.dirty = DirtyRows::Reset;
                    return;
                }
                self.total_rows -= count;

                if let Some(a) = self.visible.anchor {
                    self.visible.anchor = if a >= rem_end {
                        Some(a - count)
                    } else if a >= start {
                        if self.total_rows == 0 {
                            None
                        } else {
                            Some(start.min(self.total_rows - 1))
                        }
                    } else {
                        Some(a)
                    };
                }

                let old_end = self.visible.end();
                if rem_end <= self.visible.start {
                    self.visible.start -= count;
                } else if start < old_end {
                    if start < self.visible.start {
                        self.visible.start = start;
                    }
                    let max_start = self.total_rows.saturating_sub(self.viewport_len);
                    if self.visible.start > max_start {
                        self.visible.start = max_start;
                    }
                    self.visible.len = self
                        .viewport_len
                        .min(self.total_rows.saturating_sub(self.visible.start));
                    self.dirty.mark_range(self.visible.start, self.visible.end());
                }
            }
        }
    }

    /// Rebuilds the tracker after a [`DirtyRows::Reset`] to match a fresh model snapshot.
    pub fn reset_to(&mut self, total_rows: usize, start: usize, viewport_len: usize, anchor: Option<usize>) {
        *self = Self::new(total_rows, start, viewport_len, anchor);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_row_change_in_10k_table_reads_only_one_row() {
        let mut tracker = ModelTracker::new(10_000, 5_000, 10, Some(5_003));
        tracker.apply(ModelChange::RowChanged { row: 5_003 });
        assert_eq!(
            tracker.take_dirty(),
            DirtyRows::Range {
                start: 5_003,
                end: 5_004,
            }
        );

        // Changing a row outside the viewport marks nothing dirty.
        tracker.apply(ModelChange::RowChanged { row: 100 });
        assert_eq!(tracker.take_dirty(), DirtyRows::None);
    }

    #[test]
    fn batch_insert_before_and_inside_viewport() {
        let mut tracker = ModelTracker::new(20, 10, 5, Some(12));

        // Insert 3 rows before viewport: viewport and anchor shift right by 3.
        tracker.apply(ModelChange::RowsAdded { start: 2, count: 3 });
        assert_eq!(tracker.total_rows(), 23);
        assert_eq!(
            tracker.visible(),
            VisibleRange {
                start: 13,
                len: 5,
                anchor: Some(15),
            }
        );
        assert_eq!(tracker.take_dirty(), DirtyRows::None);

        // Insert 2 rows inside viewport at 14: rows 14..18 dirty, anchor shifts to 17.
        tracker.apply(ModelChange::RowsAdded { start: 14, count: 2 });
        assert_eq!(tracker.total_rows(), 25);
        assert_eq!(
            tracker.visible(),
            VisibleRange {
                start: 13,
                len: 5,
                anchor: Some(17),
            }
        );
        assert_eq!(
            tracker.take_dirty(),
            DirtyRows::Range { start: 14, end: 18 }
        );
    }

    #[test]
    fn delete_across_viewport_matches_rebuild() {
        let mut tracker = ModelTracker::new(10, 4, 4, Some(5));
        tracker.apply(ModelChange::RowsRemoved { start: 2, count: 5 });

        let rebuilt = ModelTracker::new(5, 1, 4, Some(2));
        assert_eq!(tracker.total_rows(), rebuilt.total_rows());
        assert_eq!(tracker.visible(), rebuilt.visible());
        assert_eq!(
            tracker.take_dirty(),
            DirtyRows::Range { start: 1, end: 5 }
        );
    }

    #[test]
    fn out_of_bounds_and_reset_fallback() {
        let mut tracker = ModelTracker::new(10, 0, 5, Some(1));
        tracker.apply(ModelChange::RowChanged { row: 10 });
        assert_eq!(tracker.take_dirty(), DirtyRows::Reset);

        tracker.apply(ModelChange::RowsAdded { start: 11, count: 1 });
        assert_eq!(tracker.take_dirty(), DirtyRows::Reset);

        tracker.apply(ModelChange::RowsRemoved { start: 8, count: 5 });
        assert_eq!(tracker.take_dirty(), DirtyRows::Reset);

        tracker.apply(ModelChange::Reset);
        assert_eq!(tracker.take_dirty(), DirtyRows::Reset);

        tracker.reset_to(3, 0, 5, Some(2));
        assert_eq!(
            tracker.visible(),
            VisibleRange {
                start: 0,
                len: 3,
                anchor: Some(2),
            }
        );
        assert_eq!(tracker.dirty(), DirtyRows::None);
    }
}
