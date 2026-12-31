//! Traceable reading cursor and per-column min/max downsampling for multi-series charts.
//!
//! Designed for `#![no_std]` and zero-heap environments:
//! - Samples are stored in fixed-capacity [`RingSeries`] buffers with monotonic [`SampleId`]s.
//! - Per-column downsampling ([`ColumnBucket`]) preserves the exact original [`SampleId`] of
//!   each column's min and max spikes.
//! - [`ChartCursor`] tracks a logical [`SampleId`] rather than a screen pixel, so zooming and
//!   scrolling keep the cursor locked onto the same logical sample.
//! - Moving the cursor yields only the narrow dirty strips for the old and new columns via
//!   [`ChartCursor::dirty_rects`], avoiding full-chart redraws.

use crate::IRect;

/// Monotonic logical sample identifier (never reused when a ring buffer wraps).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Hash)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct SampleId(pub u64);

impl SampleId {
    /// Returns the sample id shifted by `delta`, saturating at `0` and `u64::MAX`.
    #[inline]
    pub const fn saturating_add_signed(self, delta: i64) -> Self {
        Self(self.0.saturating_add_signed(delta))
    }

    /// Returns `self - other` if `self >= other`, else `None`.
    #[inline]
    pub const fn checked_sub(self, other: Self) -> Option<u64> {
        self.0.checked_sub(other.0)
    }
}

/// Result of looking up a logical [`SampleId`] in a [`RingSeries`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum SampleLookup {
    /// Sample is retained and holds a valid value.
    Value(i32),
    /// Sample is retained, but explicitly recorded as missing (`None`).
    Missing,
    /// Sample existed previously but has been overwritten by ring wrap.
    Overwritten,
    /// Sample id has not been pushed yet.
    OutOfRange,
}

/// Fixed-capacity ring buffer storing optional `i32` samples with monotonic [`SampleId`]s.
#[derive(Debug, Clone)]
pub struct RingSeries<const N: usize> {
    buf: [Option<i32>; N],
    head: usize,
    len: usize,
    next_id: u64,
    sample_rate_hz: u32,
}

impl<const N: usize> RingSeries<N> {
    /// Creates an empty ring series with the given `sample_rate_hz` (clamped to >= 1).
    pub const fn new(sample_rate_hz: u32) -> Self {
        Self {
            buf: [None; N],
            head: 0,
            len: 0,
            next_id: 0,
            sample_rate_hz: if sample_rate_hz == 0 { 1 } else { sample_rate_hz },
        }
    }

    /// Returns the series sample rate in Hz.
    #[inline]
    pub const fn sample_rate_hz(&self) -> u32 {
        self.sample_rate_hz
    }

    /// Returns the number of currently retained samples (`<= N`).
    #[inline]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` if no samples are retained.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Pushes a sample (`None` represents a missing sample) and returns its [`SampleId`].
    pub fn push(&mut self, value: Option<i32>) -> SampleId {
        let id = SampleId(self.next_id);
        self.next_id = self.next_id.saturating_add(1);
        if N == 0 {
            return id;
        }
        self.buf[self.head] = value;
        self.head = (self.head + 1) % N;
        if self.len < N {
            self.len += 1;
        }
        id
    }

    /// Returns the oldest still-retained [`SampleId`], or `None` if empty.
    #[inline]
    pub const fn oldest_id(&self) -> Option<SampleId> {
        if self.len == 0 {
            None
        } else {
            Some(SampleId(self.next_id - self.len as u64))
        }
    }

    /// Returns the newest retained [`SampleId`], or `None` if empty.
    #[inline]
    pub const fn latest_id(&self) -> Option<SampleId> {
        if self.len == 0 {
            None
        } else {
            Some(SampleId(self.next_id - 1))
        }
    }

    /// Looks up a sample by its logical [`SampleId`].
    pub fn get(&self, id: SampleId) -> SampleLookup {
        if id.0 >= self.next_id {
            return SampleLookup::OutOfRange;
        }
        let Some(oldest) = self.oldest_id() else {
            return SampleLookup::Overwritten;
        };
        if id.0 < oldest.0 {
            return SampleLookup::Overwritten;
        }
        let offset = (id.0 - oldest.0) as usize;
        let start = (self.head + N - self.len) % N;
        let idx = (start + offset) % N;
        match self.buf[idx] {
            Some(v) => SampleLookup::Value(v),
            None => SampleLookup::Missing,
        }
    }

    /// Maps a reference-series [`SampleId`] (at `ref_rate_hz`) to the nearest [`SampleId`]
    /// in this series' sample rate domain using integer arithmetic.
    #[inline]
    pub fn map_ref_id(&self, ref_id: SampleId, ref_rate_hz: u32) -> SampleId {
        if ref_rate_hz == 0 {
            return ref_id;
        }
        let num = u128::from(ref_id.0) * u128::from(self.sample_rate_hz);
        let mapped = (num + u128::from(ref_rate_hz) / 2) / u128::from(ref_rate_hz);
        SampleId(mapped.min(u128::from(u64::MAX)) as u64)
    }
}

/// Per-column min/max downsampling bucket preserving the original [`SampleId`] of each extreme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ColumnBucket {
    pub has_data: bool,
    pub min_value: i32,
    pub min_id: SampleId,
    pub max_value: i32,
    pub max_id: SampleId,
    pub missing_count: usize,
}

impl ColumnBucket {
    /// Creates an empty column bucket.
    pub const fn empty() -> Self {
        Self {
            has_data: false,
            min_value: 0,
            min_id: SampleId(0),
            max_value: 0,
            max_id: SampleId(0),
            missing_count: 0,
        }
    }

    /// Records a single original sample into this bucket.
    #[inline]
    pub fn record(&mut self, id: SampleId, value: Option<i32>) {
        match value {
            Some(v) => {
                if !self.has_data {
                    self.has_data = true;
                    self.min_value = v;
                    self.min_id = id;
                    self.max_value = v;
                    self.max_id = id;
                } else {
                    if v < self.min_value {
                        self.min_value = v;
                        self.min_id = id;
                    }
                    if v > self.max_value {
                        self.max_value = v;
                        self.max_id = id;
                    }
                }
            }
            None => {
                self.missing_count = self.missing_count.saturating_add(1);
            }
        }
    }
}

/// Visible logical-sample window for a chart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ChartViewport {
    pub start_id: SampleId,
    pub visible_count: u64,
}

impl ChartViewport {
    /// Creates a viewport starting at `start_id` spanning `visible_count` samples (`>= 1`).
    pub const fn new(start_id: SampleId, visible_count: u64) -> Self {
        Self {
            start_id,
            visible_count: if visible_count == 0 { 1 } else { visible_count },
        }
    }

    /// Shifts the viewport horizontally by `delta` logical samples.
    #[inline]
    pub fn scroll_by(&mut self, delta: i64) {
        self.start_id = self.start_id.saturating_add_signed(delta);
    }

    /// Zooms to `new_visible_count` while keeping `anchor_id` at the same relative position.
    pub fn zoom_around(&mut self, anchor_id: SampleId, new_visible_count: u64) {
        let new_count = new_visible_count.max(1);
        let old_count = self.visible_count.max(1);
        if anchor_id.0 >= self.start_id.0 {
            let offset = anchor_id.0 - self.start_id.0;
            let new_offset = (u128::from(offset) * u128::from(new_count) + u128::from(old_count) / 2)
                / u128::from(old_count);
            self.start_id = SampleId(anchor_id.0.saturating_sub(new_offset as u64));
        }
        self.visible_count = new_count;
    }

    /// Maps a logical [`SampleId`] to a pixel column in `0..width_px`, or `None` if off-screen.
    pub fn id_to_column(&self, id: SampleId, width_px: i32) -> Option<i32> {
        if width_px <= 0 {
            return None;
        }
        let offset = id.checked_sub(self.start_id)?;
        if offset >= self.visible_count {
            return None;
        }
        let col = (u128::from(offset) * u128::from(width_px as u64)) / u128::from(self.visible_count.max(1));
        Some((col as i32).min(width_px - 1))
    }

    /// Maps a pixel column in `0..width_px` to the logical [`SampleId`] at that column.
    pub fn column_to_id(&self, col: i32, width_px: i32) -> Option<SampleId> {
        if width_px <= 0 || col < 0 || col >= width_px {
            return None;
        }
        let offset = (u128::from(col as u64) * u128::from(self.visible_count.max(1)))
            / u128::from(width_px as u64);
        Some(SampleId(self.start_id.0.saturating_add(offset as u64)))
    }
}

/// Downsamples the visible range of `series` into `out` columns, preserving min/max [`SampleId`]s.
pub fn downsample_columns<const N: usize>(
    series: &RingSeries<N>,
    view: ChartViewport,
    out: &mut [ColumnBucket],
) {
    for bucket in out.iter_mut() {
        *bucket = ColumnBucket::empty();
    }
    let width = out.len();
    if width == 0 || series.is_empty() {
        return;
    }
    let view_end = view.start_id.0.saturating_add(view.visible_count);
    let Some(oldest) = series.oldest_id() else {
        return;
    };
    let Some(latest) = series.latest_id() else {
        return;
    };
    let from = view.start_id.0.max(oldest.0);
    let to = view_end.min(latest.0.saturating_add(1));
    if from >= to {
        return;
    }
    let width_i32 = width.min(i32::MAX as usize) as i32;
    for raw_id in from..to {
        let id = SampleId(raw_id);
        let Some(col) = view.id_to_column(id, width_i32) else {
            continue;
        };
        match series.get(id) {
            SampleLookup::Value(v) => out[col as usize].record(id, Some(v)),
            SampleLookup::Missing => out[col as usize].record(id, None),
            SampleLookup::Overwritten | SampleLookup::OutOfRange => {}
        }
    }
}

/// Outcome of a cursor movement request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct CursorMove {
    /// Previously visible column (if any).
    pub old_col: Option<i32>,
    /// Newly visible column (if any).
    pub new_col: Option<i32>,
    /// Whether the logical target [`SampleId`] changed.
    pub changed: bool,
}

/// Reading cursor that tracks a logical [`SampleId`] across zoom, scroll, and ring updates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ChartCursor {
    target_id: Option<SampleId>,
}

impl ChartCursor {
    /// Creates an inactive cursor.
    pub const fn new() -> Self {
        Self { target_id: None }
    }

    /// Creates a cursor positioned at `id`.
    pub const fn at(id: SampleId) -> Self {
        Self {
            target_id: Some(id),
        }
    }

    /// Returns the currently tracked logical [`SampleId`], if active and valid.
    #[inline]
    pub const fn target_id(&self) -> Option<SampleId> {
        self.target_id
    }

    /// Explicitly clears the cursor.
    #[inline]
    pub fn clear(&mut self) {
        self.target_id = None;
    }

    /// Validates the tracked sample against `series`.
    ///
    /// If the tracked sample has been overwritten by ring wrap, the cursor is explicitly
    /// invalidated (`target_id` becomes `None`) and [`SampleLookup::Overwritten`] is returned.
    pub fn validate<const N: usize>(&mut self, series: &RingSeries<N>) -> SampleLookup {
        let Some(id) = self.target_id else {
            return SampleLookup::OutOfRange;
        };
        let lookup = series.get(id);
        if matches!(lookup, SampleLookup::Overwritten) {
            self.target_id = None;
        }
        lookup
    }

    /// Reads the value from `series` aligned to the cursor's logical position (using `ref_rate_hz`).
    pub fn readout<const N: usize>(
        &self,
        series: &RingSeries<N>,
        ref_rate_hz: u32,
    ) -> SampleLookup {
        let Some(id) = self.target_id else {
            return SampleLookup::OutOfRange;
        };
        let mapped = series.map_ref_id(id, ref_rate_hz);
        series.get(mapped)
    }

    /// Moves the cursor by `delta` logical samples (e.g. keyboard/encoder input), clamped to
    /// `[oldest, latest]`.
    pub fn move_by(
        &mut self,
        delta: i64,
        oldest: SampleId,
        latest: SampleId,
        view: ChartViewport,
        width_px: i32,
    ) -> CursorMove {
        let old_col = self.target_id.and_then(|id| view.id_to_column(id, width_px));
        let base = self.target_id.unwrap_or(latest);
        let next = SampleId(base.saturating_add_signed(delta).0.clamp(oldest.0, latest.0));
        let changed = self.target_id != Some(next);
        self.target_id = Some(next);
        let new_col = view.id_to_column(next, width_px);
        CursorMove {
            old_col,
            new_col,
            changed,
        }
    }

    /// Selects a pixel column (e.g. touch input).
    ///
    /// If `buckets[col]` holds downsampled data, snaps to the bucket's original `max_id`
    /// (when `prefer_max` is `true`) or `min_id`, guaranteeing spike readings come from real data.
    pub fn select_column(
        &mut self,
        col: i32,
        width_px: i32,
        view: ChartViewport,
        buckets: &[ColumnBucket],
        prefer_max: bool,
    ) -> CursorMove {
        let old_col = self.target_id.and_then(|id| view.id_to_column(id, width_px));
        let Some(fallback_id) = view.column_to_id(col, width_px) else {
            return CursorMove {
                old_col,
                new_col: old_col,
                changed: false,
            };
        };
        let next_id = buckets
            .get(col as usize)
            .filter(|b| b.has_data)
            .map(|b| if prefer_max { b.max_id } else { b.min_id })
            .unwrap_or(fallback_id);
        let changed = self.target_id != Some(next_id);
        self.target_id = Some(next_id);
        let new_col = view.id_to_column(next_id, width_px);
        CursorMove {
            old_col,
            new_col,
            changed,
        }
    }

    /// Computes the narrow 1-px vertical dirty strips for erasing the old cursor column and
    /// drawing the new one inside `chart_rect`.
    ///
    /// Moving the cursor never requires invalidating the entire `chart_rect`.
    pub fn dirty_rects(
        &self,
        old_col: Option<i32>,
        new_col: Option<i32>,
        chart_rect: IRect,
    ) -> (Option<IRect>, Option<IRect>) {
        if old_col == new_col {
            return (None, None);
        }
        let strip = |c: Option<i32>| -> Option<IRect> {
            let col = c?;
            if col < 0 || col >= chart_rect.width() || chart_rect.is_empty() {
                return None;
            }
            Some(IRect::new(
                chart_rect.x0.saturating_add(col),
                chart_rect.y0,
                1,
                chart_rect.height(),
            ))
        };
        (strip(old_col), strip(new_col))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_tracks_same_logical_sample_across_zoom_and_scroll() {
        let mut series = RingSeries::<64>::new(100);
        for i in 0..40 {
            series.push(Some(i * 10));
        }

        let target = SampleId(20);
        let cursor = ChartCursor::at(target);
        let mut view = ChartViewport::new(SampleId(0), 40);
        assert_eq!(view.id_to_column(target, 40), Some(20));

        view.scroll_by(10);
        assert_eq!(cursor.target_id(), Some(target));
        assert_eq!(view.id_to_column(target, 40), Some(10));

        view.zoom_around(target, 20);
        assert_eq!(cursor.target_id(), Some(target));
        assert_eq!(cursor.readout(&series, 100), SampleLookup::Value(200));
        assert!(view.id_to_column(target, 40).is_some());
    }

    #[test]
    fn spike_reading_preserves_original_sample_id() {
        let mut series = RingSeries::<32>::new(100);
        for i in 0..20 {
            let v = if i == 13 { 999 } else { i };
            series.push(Some(v));
        }

        let view = ChartViewport::new(SampleId(0), 20);
        let mut buckets = [ColumnBucket::empty(); 4];
        downsample_columns(&series, view, &mut buckets);

        // Column 2 covers samples 10..15, so its max spike must point to SampleId(13).
        assert!(buckets[2].has_data);
        assert_eq!(buckets[2].max_value, 999);
        assert_eq!(buckets[2].max_id, SampleId(13));

        let mut cursor = ChartCursor::new();
        let mv = cursor.select_column(2, 4, view, &buckets, true);
        assert!(mv.changed);
        assert_eq!(cursor.target_id(), Some(SampleId(13)));
        assert_eq!(cursor.readout(&series, 100), SampleLookup::Value(999));
    }

    #[test]
    fn overwritten_sample_explicitly_invalidates_cursor() {
        let mut series = RingSeries::<4>::new(100);
        for i in 0..4 {
            series.push(Some(i));
        }
        let mut cursor = ChartCursor::at(SampleId(0));
        assert_eq!(cursor.validate(&series), SampleLookup::Value(0));

        // Push one more sample to overwrite SampleId(0).
        series.push(Some(42));
        assert_eq!(cursor.validate(&series), SampleLookup::Overwritten);
        assert_eq!(cursor.target_id(), None);
    }

    #[test]
    fn multi_rate_and_missing_sample_readout() {
        let mut fast = RingSeries::<16>::new(100);
        let mut slow = RingSeries::<16>::new(50);
        for i in 0..10 {
            fast.push(Some(i));
        }
        slow.push(Some(100));
        slow.push(None); // missing sample at id 1
        slow.push(Some(200));

        let cursor = ChartCursor::at(SampleId(2)); // 100Hz sample 2 -> 50Hz sample 1
        assert_eq!(cursor.readout(&fast, 100), SampleLookup::Value(2));
        assert_eq!(cursor.readout(&slow, 100), SampleLookup::Missing);

        let cursor2 = ChartCursor::at(SampleId(4)); // 100Hz sample 4 -> 50Hz sample 2
        assert_eq!(cursor2.readout(&slow, 100), SampleLookup::Value(200));
    }

    #[test]
    fn moving_cursor_produces_only_narrow_dirty_strips() {
        let view = ChartViewport::new(SampleId(0), 100);
        let rect = IRect::new(10, 20, 100, 50);
        let mut cursor = ChartCursor::at(SampleId(10));

        let mv = cursor.move_by(5, SampleId(0), SampleId(99), view, 100);
        assert_eq!(mv.old_col, Some(10));
        assert_eq!(mv.new_col, Some(15));
        assert!(mv.changed);

        let (old_dirty, new_dirty) = cursor.dirty_rects(mv.old_col, mv.new_col, rect);
        assert_eq!(old_dirty, Some(IRect::new(20, 20, 1, 50)));
        assert_eq!(new_dirty, Some(IRect::new(25, 20, 1, 50)));
    }
}
