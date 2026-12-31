//! Animated list insertion and removal exit retention.
//!
//! Preserves a minimal draw description for removed rows so they can visually
//! animate out after leaving the backing model, while immediately disabling
//! hit testing on removed items. Neighboring rows only interpolate their Y
//! offset instead of refetching model data every frame.

/// Collection structure change matching row-level diff notifications.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ListChange {
    /// `count` rows were inserted starting at `index`.
    Inserted { index: usize, count: usize },
    /// `count` rows were removed starting at `index`.
    Removed { index: usize, count: usize },
    /// Model was reset to `len` rows; drop all in-flight transitions.
    Reset { len: usize },
}

/// Minimal visual snapshot retained for a removed row during exit animation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ExitSnapshot<D> {
    /// Anchor row index at removal time (shifted by subsequent inserts/removes).
    pub index: usize,
    /// Visual Y position in pixels relative to the list origin when captured.
    pub y_px: i32,
    /// Minimal caller-supplied draw description (e.g. text/icon token or color).
    pub payload: D,
    /// Always `false` for removed rows: hit testing is disabled immediately.
    pub hit_enabled: bool,
}

/// An in-flight exit animation slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ExitSlot<D> {
    /// Retained visual snapshot of the removed row.
    pub snapshot: ExitSnapshot<D>,
    /// Elapsed time in milliseconds.
    pub elapsed_ms: u32,
    /// Total duration in milliseconds.
    pub duration_ms: u32,
}

impl<D> ExitSlot<D> {
    /// Remaining visibility ratio in Q16 (`65536` at start, `0` when finished).
    #[inline]
    pub const fn remaining_q16(&self) -> u32 {
        if self.duration_ms == 0 || self.elapsed_ms >= self.duration_ms {
            return 0;
        }
        let rem = (self.duration_ms - self.elapsed_ms) as u64;
        ((rem << 16) / self.duration_ms as u64) as u32
    }
}

/// An in-flight row offset shift caused by an insertion or removal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RowShift {
    /// Rows with index `>= from_index` receive this offset delta.
    from_index: usize,
    /// Initial pixel offset delta (interpolated toward `0`).
    initial_dy_px: i32,
    /// Elapsed time in milliseconds.
    elapsed_ms: u32,
    /// Total duration in milliseconds.
    duration_ms: u32,
}

impl RowShift {
    #[inline]
    fn current_dy_px(&self) -> i32 {
        if self.duration_ms == 0 || self.elapsed_ms >= self.duration_ms {
            return 0;
        }
        let rem = (self.duration_ms - self.elapsed_ms) as i64;
        ((self.initial_dy_px as i64 * rem) / self.duration_ms as i64) as i32
    }
}

/// Fixed-capacity, zero-heap animator for list insert/remove transitions.
///
/// - When rows are removed, up to `MAX_EXITS` minimal snapshots are retained
///   with `hit_enabled = false`.
/// - When all `MAX_EXITS` slots are full, overflow removals immediately land
///   in their final state (no stale slots, no heap allocation).
/// - Neighboring surviving rows only interpolate their Y offset via
///   [`Self::row_y_px`].
#[derive(Debug, Clone)]
pub struct ListExitAnimator<D: Copy, const MAX_EXITS: usize> {
    item_count: usize,
    row_height_px: i32,
    duration_ms: u32,
    exits: [Option<ExitSlot<D>>; MAX_EXITS],
    shifts: [Option<RowShift>; MAX_EXITS],
}

impl<D: Copy, const MAX_EXITS: usize> ListExitAnimator<D, MAX_EXITS> {
    /// Creates a new animator for a list with `item_count` rows.
    pub const fn new(item_count: usize, row_height_px: i32, duration_ms: u32) -> Self {
        Self {
            item_count,
            row_height_px: if row_height_px < 0 { 0 } else { row_height_px },
            duration_ms,
            exits: [None; MAX_EXITS],
            shifts: [None; MAX_EXITS],
        }
    }

    /// Current logical row count after applying all changes.
    #[inline]
    pub const fn item_count(&self) -> usize {
        self.item_count
    }

    /// Number of currently active exit animation slots.
    pub fn active_exit_count(&self) -> usize {
        let mut n = 0;
        for slot in &self.exits {
            if slot.is_some() {
                n += 1;
            }
        }
        n
    }

    /// Returns `true` if any exit slot or row offset shift is still animating.
    pub fn is_animating(&self) -> bool {
        self.exits.iter().any(Option::is_some) || self.shifts.iter().any(Option::is_some)
    }

    /// Applies an insertion at `index` of `count` rows.
    pub fn on_insert(&mut self, index: usize, count: usize) {
        if count == 0 {
            return;
        }
        let clamped = index.min(self.item_count);
        self.item_count = self.item_count.saturating_add(count);

        // Shift existing exit anchors at or after the insertion point.
        for s in self.exits.iter_mut().flatten() {
            if s.snapshot.index >= clamped {
                s.snapshot.index = s.snapshot.index.saturating_add(count);
                s.snapshot.y_px = s
                    .snapshot
                    .y_px
                    .saturating_add((count as i32).saturating_mul(self.row_height_px));
            }
        }

        // Shift existing row-offset anchors and record a new negative->0 slide
        // so rows below the insertion animate smoothly downward.
        for s in self.shifts.iter_mut().flatten() {
            if s.from_index >= clamped {
                s.from_index = s.from_index.saturating_add(count);
            }
        }

        let dy = -(count as i32).saturating_mul(self.row_height_px);
        self.push_shift(clamped, dy);
    }

    /// Applies a removal of `count` rows starting at `index`.
    ///
    /// `capture` is called once per removed row with its index before removal
    /// to obtain the minimal draw description. Returns the number of removed
    /// rows retained in exit slots (may be less than `count` when saturated).
    pub fn on_remove(
        &mut self,
        index: usize,
        count: usize,
        mut capture: impl FnMut(usize) -> D,
    ) -> usize {
        if count == 0 || index >= self.item_count {
            return 0;
        }
        let actual_count = count.min(self.item_count - index);
        let mut retained = 0;

        for offset in 0..actual_count {
            let row_idx = index + offset;
            let y_px = self.row_y_px(row_idx);
            let payload = capture(row_idx);
            if self.duration_ms > 0
                && let Some(slot) = self.exits.iter_mut().find(|s| s.is_none())
            {
                *slot = Some(ExitSlot {
                    snapshot: ExitSnapshot {
                        index,
                        y_px,
                        payload,
                        hit_enabled: false,
                    },
                    elapsed_ms: 0,
                    duration_ms: self.duration_ms,
                });
                retained += 1;
            }
        }

        self.item_count -= actual_count;

        // Shift existing exit anchors that were below the removed range.
        for s in self.exits.iter_mut().flatten() {
            if s.snapshot.index > index {
                s.snapshot.index = s.snapshot.index.saturating_sub(actual_count).max(index);
            }
        }

        for s in self.shifts.iter_mut().flatten() {
            if s.from_index > index {
                s.from_index = s.from_index.saturating_sub(actual_count).max(index);
            }
        }

        // Surviving rows below `index` slide upward from positive->0.
        if index < self.item_count {
            let dy = (actual_count as i32).saturating_mul(self.row_height_px);
            self.push_shift(index, dy);
        }

        retained
    }

    /// Resets the animator directly to `new_len`, clearing all active slots.
    pub fn on_reset(&mut self, new_len: usize) {
        self.item_count = new_len;
        self.exits = [None; MAX_EXITS];
        self.shifts = [None; MAX_EXITS];
    }

    /// Advances all active exit animations and row shifts by `dt_ms`.
    ///
    /// Releases completed slots and returns `true` if any animation remains.
    pub fn tick(&mut self, dt_ms: u32) -> bool {
        let mut active = false;

        for slot in &mut self.exits {
            if let Some(s) = slot {
                s.elapsed_ms = s.elapsed_ms.saturating_add(dt_ms);
                if s.elapsed_ms >= s.duration_ms {
                    *slot = None;
                } else {
                    active = true;
                }
            }
        }

        for sh in &mut self.shifts {
            if let Some(s) = sh {
                s.elapsed_ms = s.elapsed_ms.saturating_add(dt_ms);
                if s.elapsed_ms >= s.duration_ms {
                    *sh = None;
                } else {
                    active = true;
                }
            }
        }

        active
    }

    /// Interpolated visual Y position in pixels for surviving row `index`.
    pub fn row_y_px(&self, index: usize) -> i32 {
        let mut y = (index as i32).saturating_mul(self.row_height_px);
        for s in self.shifts.iter().flatten() {
            if index >= s.from_index {
                y = y.saturating_add(s.current_dy_px());
            }
        }
        y
    }

    /// Hit-tests `y_px` against surviving rows only.
    ///
    /// Exiting rows always have `hit_enabled == false` and are never returned.
    pub fn hit_test_row(&self, y_px: i32) -> Option<usize> {
        if self.row_height_px <= 0 {
            return None;
        }
        for i in 0..self.item_count {
            let y0 = self.row_y_px(i);
            let y1 = y0.saturating_add(self.row_height_px);
            if y_px >= y0 && y_px < y1 {
                return Some(i);
            }
        }
        None
    }

    /// Iterates over all currently active exit animation slots.
    pub fn active_exits(&self) -> impl Iterator<Item = &ExitSlot<D>> {
        self.exits.iter().filter_map(Option::as_ref)
    }

    fn push_shift(&mut self, from_index: usize, initial_dy_px: i32) {
        if self.duration_ms == 0 || initial_dy_px == 0 {
            return;
        }
        if let Some(slot) = self.shifts.iter_mut().find(|s| s.is_none()) {
            *slot = Some(RowShift {
                from_index,
                initial_dy_px,
                elapsed_ms: 0,
                duration_ms: self.duration_ms,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remove_disables_hit_and_releases_slot() {
        let mut anim = ListExitAnimator::<u32, 4>::new(3, 20, 200);
        let retained = anim.on_remove(1, 1, |i| 100 + i as u32);
        assert_eq!(retained, 1);
        assert_eq!(anim.item_count(), 2);
        assert_eq!(anim.active_exit_count(), 1);

        let slot = anim.active_exits().next().unwrap();
        assert_eq!(slot.snapshot.payload, 101);
        assert!(!slot.snapshot.hit_enabled);
        assert_eq!(slot.snapshot.y_px, 20);
        assert!(slot.remaining_q16() > 0);

        // Surviving row 1 (was 2) slides up from 40px toward 20px.
        assert_eq!(anim.row_y_px(1), 40);
        assert!(anim.tick(100));
        assert_eq!(anim.row_y_px(1), 30);

        // Complete animation: slot released, row at final Y.
        assert!(!anim.tick(100));
        assert_eq!(anim.active_exit_count(), 0);
        assert_eq!(anim.row_y_px(1), 20);
    }

    #[test]
    fn consecutive_remove_insert_same_index_and_last_row() {
        let mut anim = ListExitAnimator::<u32, 4>::new(4, 16, 100);
        // Remove last row.
        assert_eq!(anim.on_remove(3, 1, |i| i as u32), 1);
        assert_eq!(anim.item_count(), 3);
        // Remove same position twice in a row.
        assert_eq!(anim.on_remove(1, 1, |i| 10 + i as u32), 1);
        assert_eq!(anim.on_remove(1, 1, |i| 20 + i as u32), 1);
        assert_eq!(anim.item_count(), 1);
        // Insert back during active exit animation.
        anim.on_insert(1, 2);
        assert_eq!(anim.item_count(), 3);
        // Tick to completion: all slots released, final geometry exact.
        assert!(!anim.tick(100));
        assert!(!anim.is_animating());
        assert_eq!(anim.row_y_px(0), 0);
        assert_eq!(anim.row_y_px(1), 16);
        assert_eq!(anim.row_y_px(2), 32);
    }

    #[test]
    fn full_slots_drop_overflow_to_final_state() {
        let mut anim = ListExitAnimator::<u32, 2>::new(5, 10, 100);
        let retained = anim.on_remove(0, 4, |i| i as u32);
        assert_eq!(retained, 2);
        assert_eq!(anim.active_exit_count(), 2);
        assert_eq!(anim.item_count(), 1);
        // Only the 1 surviving row can be hit-tested.
        assert_eq!(anim.hit_test_row(5), None);
        assert!(!anim.tick(100));
        assert_eq!(anim.active_exit_count(), 0);
        assert_eq!(anim.row_y_px(0), 0);
        assert_eq!(anim.hit_test_row(5), Some(0));
    }

    #[test]
    fn reset_clears_all_in_flight_state() {
        let mut anim = ListExitAnimator::<u32, 2>::new(4, 12, 150);
        anim.on_remove(1, 1, |i| i as u32);
        assert!(anim.is_animating());
        anim.on_reset(10);
        assert_eq!(anim.item_count(), 10);
        assert!(!anim.is_animating());
        assert_eq!(anim.active_exit_count(), 0);
        assert_eq!(anim.row_y_px(5), 60);
    }
}
