//! Variable-height list anchor tracking with fixed-capacity height caching.
//!
//! Preserves the viewport position of an anchored row when rows above it are
//! inserted, re-measured, or when the font/estimated height changes. Separates
//! layout compensation (`reconcile`) from user-initiated scrolling (`scroll_by`).

/// Stable identifier for a list row.
pub type RowKey = u64;

/// A visible row pinned relative to the viewport top edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct RowAnchor {
    /// Stable key of the anchored row.
    pub key: RowKey,
    /// Row top Y minus `scroll_offset` (pixels relative to viewport top).
    pub offset_in_viewport: i32,
}

#[derive(Debug, Clone, Copy, Default)]
struct HeightEntry {
    key: RowKey,
    height: i32,
    valid: bool,
}

/// Fixed-capacity, zero-heap ring cache for measured row heights.
///
/// When full, inserting a new key overwrites the oldest slot so scrolling and
/// measurement continue without allocation or blocking.
#[derive(Debug, Clone)]
pub struct HeightCache<const CAP: usize> {
    entries: [HeightEntry; CAP],
    cursor: usize,
    len: usize,
}

impl<const CAP: usize> Default for HeightCache<CAP> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const CAP: usize> HeightCache<CAP> {
    /// Creates an empty cache with capacity `CAP`.
    pub const fn new() -> Self {
        Self {
            entries: [HeightEntry {
                key: 0,
                height: 0,
                valid: false,
            }; CAP],
            cursor: 0,
            len: 0,
        }
    }

    /// Maximum number of measured row heights retained.
    #[inline]
    pub const fn capacity(&self) -> usize {
        CAP
    }

    /// Number of currently stored entries.
    #[inline]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when no entries are stored.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns the measured height for `key`, if cached.
    pub fn get(&self, key: RowKey) -> Option<i32> {
        let mut i = 0;
        while i < CAP {
            let entry = self.entries[i];
            if entry.valid && entry.key == key {
                return Some(entry.height);
            }
            i += 1;
        }
        None
    }

    /// Records the measured height for `key`.
    ///
    /// Updates in place when `key` already exists; otherwise writes into the
    /// next ring slot (evicting the oldest entry if full).
    pub fn set(&mut self, key: RowKey, height: i32) {
        if CAP == 0 {
            return;
        }
        let h = height.max(1);
        let mut i = 0;
        while i < CAP {
            if self.entries[i].valid && self.entries[i].key == key {
                self.entries[i].height = h;
                return;
            }
            i += 1;
        }
        let slot = &mut self.entries[self.cursor];
        if !slot.valid {
            self.len += 1;
        }
        *slot = HeightEntry {
            key,
            height: h,
            valid: true,
        };
        self.cursor = (self.cursor + 1) % CAP;
    }

    /// Clears all measured heights (e.g. after a font change).
    pub fn clear(&mut self) {
        self.entries = [HeightEntry {
            key: 0,
            height: 0,
            valid: false,
        }; CAP];
        self.cursor = 0;
        self.len = 0;
    }
}

/// Scroll and anchor state for a variable-height list.
#[derive(Debug, Clone)]
pub struct AnchoredListState<const CAP: usize> {
    scroll_offset: i32,
    estimated_row_height: i32,
    anchor: Option<RowAnchor>,
    anchor_index_hint: usize,
    heights: HeightCache<CAP>,
}

impl<const CAP: usize> AnchoredListState<CAP> {
    /// Creates a new state with the given fallback estimated row height.
    pub const fn new(estimated_row_height: i32) -> Self {
        let est = if estimated_row_height < 1 {
            1
        } else {
            estimated_row_height
        };
        Self {
            scroll_offset: 0,
            estimated_row_height: est,
            anchor: None,
            anchor_index_hint: 0,
            heights: HeightCache::new(),
        }
    }

    /// Current scroll offset from the top of the list (pixels).
    #[inline]
    pub const fn scroll_offset(&self) -> i32 {
        self.scroll_offset
    }

    /// Currently pinned viewport anchor, if any.
    #[inline]
    pub const fn anchor(&self) -> Option<RowAnchor> {
        self.anchor
    }

    /// Fallback row height used for unmeasured rows.
    #[inline]
    pub const fn estimated_row_height(&self) -> i32 {
        self.estimated_row_height
    }

    /// Read-only access to the measured row height cache.
    #[inline]
    pub const fn heights(&self) -> &HeightCache<CAP> {
        &self.heights
    }

    /// Returns the measured height for `key`, or `estimated_row_height` if unmeasured.
    #[inline]
    pub fn row_height(&self, key: RowKey) -> i32 {
        self.heights.get(key).unwrap_or(self.estimated_row_height)
    }

    /// Records a measured row height without altering the current scroll offset.
    #[inline]
    pub fn record_height(&mut self, key: RowKey, height: i32) {
        self.heights.set(key, height);
    }

    /// Updates the fallback estimated row height (clamped to `>= 1`).
    #[inline]
    pub fn set_estimated_height(&mut self, estimated: i32) {
        self.estimated_row_height = estimated.max(1);
    }

    /// Clears all measured heights (for example when switching fonts) while
    /// keeping the current anchor so `reconcile` can preserve its position.
    #[inline]
    pub fn clear_measured_heights(&mut self) {
        self.heights.clear();
    }

    /// Computes the Y coordinate of row `index` from the top of the list.
    pub fn row_y(&self, keys: &[RowKey], index: usize) -> i32 {
        let end = index.min(keys.len());
        let mut y = 0i32;
        for &key in &keys[..end] {
            y = y.saturating_add(self.row_height(key));
        }
        y
    }

    /// Total content height across all `keys`.
    pub fn total_height(&self, keys: &[RowKey]) -> i32 {
        self.row_y(keys, keys.len())
    }

    /// Captures the first visible row at or below `scroll_offset` as the anchor.
    pub fn capture_anchor(&mut self, keys: &[RowKey]) {
        if keys.is_empty() {
            self.anchor = None;
            self.anchor_index_hint = 0;
            return;
        }
        let mut y = 0i32;
        for (idx, &key) in keys.iter().enumerate() {
            let h = self.row_height(key);
            if y.saturating_add(h) > self.scroll_offset {
                self.anchor = Some(RowAnchor {
                    key,
                    offset_in_viewport: y.saturating_sub(self.scroll_offset),
                });
                self.anchor_index_hint = idx;
                return;
            }
            y = y.saturating_add(h);
        }
        let last_idx = keys.len() - 1;
        let last_key = keys[last_idx];
        let last_y = y.saturating_sub(self.row_height(last_key));
        self.anchor = Some(RowAnchor {
            key: last_key,
            offset_in_viewport: last_y.saturating_sub(self.scroll_offset),
        });
        self.anchor_index_hint = last_idx;
    }

    /// Applies a **user-initiated** scroll delta, clamps to valid bounds, and
    /// updates the anchor to reflect the new viewport position.
    pub fn scroll_by(&mut self, delta: i32, keys: &[RowKey], viewport_height: i32) {
        let max_scroll = self.total_height(keys).saturating_sub(viewport_height.max(0)).max(0);
        self.scroll_offset = self.scroll_offset.saturating_add(delta).clamp(0, max_scroll);
        self.capture_anchor(keys);
    }

    /// Reconciles `scroll_offset` after insertions, removals, font changes, or
    /// re-measurements so the anchored row stays at its previous viewport offset.
    ///
    /// Returns the compensation delta (`new_scroll_offset - old_scroll_offset`).
    /// If the anchored key was deleted, selects the nearest valid item in `keys`.
    pub fn reconcile(&mut self, keys: &[RowKey], viewport_height: i32) -> i32 {
        let old_scroll = self.scroll_offset;
        if keys.is_empty() {
            self.scroll_offset = 0;
            self.anchor = None;
            self.anchor_index_hint = 0;
            return self.scroll_offset.saturating_sub(old_scroll);
        }

        let Some(anchor) = self.anchor else {
            self.capture_anchor(keys);
            let max_scroll = self.total_height(keys).saturating_sub(viewport_height.max(0)).max(0);
            self.scroll_offset = self.scroll_offset.clamp(0, max_scroll);
            return self.scroll_offset.saturating_sub(old_scroll);
        };

        let (idx, resolved_key) = if let Some(found) = keys.iter().position(|&k| k == anchor.key) {
            (found, anchor.key)
        } else {
            let fallback_idx = self.anchor_index_hint.min(keys.len() - 1);
            (fallback_idx, keys[fallback_idx])
        };

        let new_row_y = self.row_y(keys, idx);
        let max_scroll = self.total_height(keys).saturating_sub(viewport_height.max(0)).max(0);
        let target_scroll = new_row_y
            .saturating_sub(anchor.offset_in_viewport)
            .clamp(0, max_scroll);

        self.scroll_offset = target_scroll;
        self.anchor_index_hint = idx;
        self.anchor = Some(RowAnchor {
            key: resolved_key,
            offset_in_viewport: new_row_y.saturating_sub(target_scroll),
        });

        target_scroll.saturating_sub(old_scroll)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_anchor_when_inserting_rows_above() {
        let mut state: AnchoredListState<16> = AnchoredListState::new(20);
        let keys = [1, 2, 3, 4, 5, 6];
        state.scroll_by(45, &keys, 60);
        let before = state.anchor().unwrap();
        assert_eq!(before.key, 3); // row 3 starts at y=40, offset=-5
        assert_eq!(before.offset_in_viewport, -5);

        // Insert two rows above viewport.
        let updated = [100, 101, 1, 2, 3, 4, 5, 6];
        let comp = state.reconcile(&updated, 60);
        assert_eq!(comp, 40);
        let after = state.anchor().unwrap();
        assert_eq!(after.key, 3);
        let screen_y = state.row_y(&updated, 4) - state.scroll_offset();
        assert!((screen_y - before.offset_in_viewport).abs() <= 1);
    }

    #[test]
    fn preserves_anchor_on_font_change_and_estimate_update() {
        let mut state: AnchoredListState<16> = AnchoredListState::new(16);
        let keys = [1, 2, 3, 4, 5, 6, 7, 8];
        state.record_height(1, 20);
        state.record_height(2, 24);
        state.scroll_by(50, &keys, 48);
        let before = state.anchor().unwrap();

        // Simulate font switch: clear measured heights and change estimate.
        state.clear_measured_heights();
        state.set_estimated_height(28);
        state.reconcile(&keys, 48);

        let idx = keys.iter().position(|&k| k == before.key).unwrap();
        let screen_y = state.row_y(&keys, idx) - state.scroll_offset();
        assert!((screen_y - before.offset_in_viewport).abs() <= 1);
    }

    #[test]
    fn selects_nearest_valid_item_when_anchor_deleted() {
        let mut state: AnchoredListState<16> = AnchoredListState::new(20);
        let keys = [10, 20, 30, 40, 50];
        state.scroll_by(40, &keys, 40);
        assert_eq!(state.anchor().unwrap().key, 30);

        // Delete anchor key 30 -> nearest valid item is index 2 (key 40).
        let updated = [10, 20, 40, 50];
        state.reconcile(&updated, 40);
        assert_eq!(state.anchor().unwrap().key, 40);

        // Delete everything -> clears anchor and resets scroll.
        state.reconcile(&[], 40);
        assert_eq!(state.anchor(), None);
        assert_eq!(state.scroll_offset(), 0);
    }

    #[test]
    fn scrolls_normally_when_height_cache_is_full() {
        let mut state: AnchoredListState<4> = AnchoredListState::new(10);
        let keys = [1, 2, 3, 4, 5, 6, 7, 8];
        for (i, &k) in keys.iter().enumerate() {
            state.record_height(k, 10 + (i as i32) * 2);
        }
        assert_eq!(state.heights().len(), 4);
        assert_eq!(state.heights().capacity(), 4);

        state.scroll_by(30, &keys, 30);
        assert_eq!(state.scroll_offset(), 30);
        assert!(state.anchor().is_some());
    }
}
