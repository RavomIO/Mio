//! Finite-row looping roller selector (`#![no_std]`, zero-heap).
//!
//! Maps logical row indices onto a borrowed `&[&str]` slice using modular
//! arithmetic so options are never duplicated. Sub-row offsets are kept
//! normalized in `[-Q16_HALF, Q16_HALF)` so that at any moment there is
//! exactly one centered selection and scrolling any number of steps causes
//! zero cumulative drift and zero memory growth.

use crate::motion::Q16_ONE;

const Q16_ONE_I32: i32 = Q16_ONE as i32;
const Q16_HALF: i32 = Q16_ONE_I32 / 2;

/// A single visible slot projected from a [`Roller`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RollerRow<'a> {
    /// Slot index in `0..visible_rows`.
    pub slot: usize,
    /// Borrowed option index in `0..options.len()`.
    pub option_index: usize,
    /// Borrowed option text (no copy/allocation).
    pub label: &'a str,
    /// True only for the single centered selection slot.
    pub is_center: bool,
    /// Pixel offset relative to the center slot (0 when centered & snapped).
    pub y_offset_px: i32,
}

/// Finite-row looping roller selector with encoder/step and sub-row scroll support.
#[derive(Debug, Clone, Copy)]
pub struct Roller<'a> {
    options: &'a [&'a str],
    selected: usize,
    /// Sub-row fractional offset in Q16 fixed-point, always normalized to
    /// `[-Q16_HALF, Q16_HALF)` when options are non-empty, or `0` when empty.
    offset_q16: i32,
    row_height_px: i32,
    visible_rows: usize,
    wrap: bool,
    confirmed: Option<usize>,
}

impl<'a> Roller<'a> {
    /// Creates a new looping roller over borrowed `options`.
    ///
    /// `visible_rows` is clamped to at least 1. `row_height_px` is clamped to at least 1.
    pub const fn new(options: &'a [&'a str], visible_rows: usize, row_height_px: i32) -> Self {
        let visible_rows = if visible_rows == 0 { 1 } else { visible_rows };
        let row_height_px = if row_height_px <= 0 { 1 } else { row_height_px };
        Self {
            options,
            selected: 0,
            offset_q16: 0,
            row_height_px,
            visible_rows,
            wrap: true,
            confirmed: None,
        }
    }

    /// Enables or disables首尾循环 (wrap-around) behavior.
    #[inline]
    pub const fn with_wrap(mut self, wrap: bool) -> Self {
        self.wrap = wrap;
        self
    }

    /// Returns the number of options.
    #[inline]
    pub const fn len(&self) -> usize {
        self.options.len()
    }

    /// Returns `true` if the roller has no options.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.options.is_empty()
    }

    /// Returns the number of finite visible rows.
    #[inline]
    pub const fn visible_rows(&self) -> usize {
        self.visible_rows
    }

    /// Returns the row height in pixels.
    #[inline]
    pub const fn row_height_px(&self) -> i32 {
        self.row_height_px
    }

    /// Returns the slot index of the center row within `0..visible_rows`.
    #[inline]
    pub const fn center_slot(&self) -> usize {
        self.visible_rows / 2
    }

    /// Returns whether wrap-around is enabled.
    #[inline]
    pub const fn is_wrapping(&self) -> bool {
        self.wrap
    }

    /// Returns the currently centered option index, or `None` when empty.
    #[inline]
    pub const fn selected_index(&self) -> Option<usize> {
        if self.options.is_empty() {
            None
        } else {
            Some(self.selected)
        }
    }

    /// Returns the currently centered borrowed option label, or `None` when empty.
    #[inline]
    pub const fn selected_str(&self) -> Option<&'a str> {
        if self.options.is_empty() {
            None
        } else {
            Some(self.options[self.selected])
        }
    }

    /// Returns the normalized sub-row fractional offset in Q16 fixed-point.
    ///
    /// Always lies in `[-Q16_HALF, Q16_HALF)`.
    #[inline]
    pub const fn offset_q16(&self) -> i32 {
        self.offset_q16
    }

    /// Returns the last confirmed option index, if any.
    #[inline]
    pub const fn confirmed_index(&self) -> Option<usize> {
        self.confirmed
    }

    /// Sets the selected index directly (wrapped or clamped) and snaps sub-row offset to `0`.
    pub fn set_selected(&mut self, index: isize) {
        if self.options.is_empty() {
            self.selected = 0;
            self.offset_q16 = 0;
            return;
        }
        self.selected = self.normalize_index(index);
        self.offset_q16 = 0;
    }

    /// Steps the roller by `delta_rows` logical rows (suitable for rotary encoders).
    ///
    /// Resets any residual sub-row offset to `0` so repeated steps never drift.
    pub fn step(&mut self, delta_rows: isize) {
        if self.options.is_empty() {
            self.selected = 0;
            self.offset_q16 = 0;
            return;
        }
        let next = (self.selected as isize).wrapping_add(delta_rows);
        self.selected = self.normalize_index(next);
        self.offset_q16 = 0;
    }

    /// Scrolls by a sub-row delta in Q16 fixed-point row units.
    ///
    /// Immediately carries whole rows into `selected` and normalizes `offset_q16`
    /// into `[-Q16_HALF, Q16_HALF)`, guaranteeing exactly one centered value and
    /// zero cumulative drift.
    pub fn scroll_q16(&mut self, delta_q16: i32) {
        if self.options.is_empty() {
            self.selected = 0;
            self.offset_q16 = 0;
            return;
        }
        let total = (self.offset_q16 as i64) + (delta_q16 as i64);
        // Round to nearest integer row using Euclidean carry so remainder is in [-Q16_HALF, Q16_HALF).
        let shifted = total + (Q16_HALF as i64);
        let row_carry = shifted.div_euclid(Q16_ONE_I32 as i64) as isize;
        let remainder = shifted.rem_euclid(Q16_ONE_I32 as i64) as i32 - Q16_HALF;

        let len = self.options.len() as isize;
        if self.wrap {
            let next = ((self.selected as isize).rem_euclid(len) + row_carry.rem_euclid(len))
                .rem_euclid(len);
            self.selected = next as usize;
            self.offset_q16 = remainder;
        } else {
            let max_idx = len - 1;
            let raw = (self.selected as isize).saturating_add(row_carry);
            if raw < 0 {
                self.selected = 0;
                self.offset_q16 = 0;
            } else if raw > max_idx {
                self.selected = max_idx as usize;
                self.offset_q16 = 0;
            } else {
                self.selected = raw as usize;
                self.offset_q16 = remainder;
            }
        }
    }

    /// Scrolls by a pixel delta converted into Q16 row units.
    pub fn scroll_px(&mut self, delta_px: i32) {
        if self.options.is_empty() || delta_px == 0 {
            return;
        }
        let delta_q16 = ((delta_px as i64) * (Q16_ONE as i64) / (self.row_height_px as i64)) as i32;
        self.scroll_q16(delta_q16);
    }

    /// Snaps the roller cleanly to the nearest centered row (`offset_q16 = 0`).
    #[inline]
    pub fn snap(&mut self) {
        self.offset_q16 = 0;
    }

    /// Confirms the currently centered selection and returns its index (or `None` if empty).
    #[inline]
    pub fn confirm(&mut self) -> Option<usize> {
        let idx = self.selected_index();
        self.confirmed = idx;
        idx
    }

    /// Maps a finite visible window slot (`0..visible_rows`) to its borrowed option row.
    ///
    /// Returns `None` if `options` is empty, `slot >= visible_rows`, or when `wrap == false`
    /// and the logical row falls outside `0..options.len()`.
    pub fn visible_row_at(&self, slot: usize) -> Option<RollerRow<'a>> {
        if self.options.is_empty() || slot >= self.visible_rows {
            return None;
        }
        let center = self.center_slot();
        let rel = (slot as isize) - (center as isize);
        let logical = (self.selected as isize) + rel;

        let option_index = if self.wrap {
            logical.rem_euclid(self.options.len() as isize) as usize
        } else if logical < 0 || logical >= self.options.len() as isize {
            return None;
        } else {
            logical as usize
        };

        let frac_px = ((self.offset_q16 as i64) * (self.row_height_px as i64)
            / (Q16_ONE as i64)) as i32;
        let y_offset_px = (rel as i32) * self.row_height_px - frac_px;

        Some(RollerRow {
            slot,
            option_index,
            label: self.options[option_index],
            is_center: slot == center,
            y_offset_px,
        })
    }

    /// Iterates over the finite visible slots (`0..visible_rows`) without heap allocation.
    #[inline]
    pub fn visible_rows_iter(&self) -> impl Iterator<Item = Option<RollerRow<'a>>> + '_ {
        (0..self.visible_rows).map(|slot| self.visible_row_at(slot))
    }

    #[inline]
    fn normalize_index(&self, index: isize) -> usize {
        let len = self.options.len() as isize;
        if self.wrap {
            index.rem_euclid(len) as usize
        } else {
            index.clamp(0, len - 1) as usize
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_roller_has_no_selection() {
        let mut r = Roller::new(&[], 5, 16);
        assert!(r.is_empty());
        assert_eq!(r.selected_index(), None);
        assert_eq!(r.selected_str(), None);
        assert_eq!(r.confirm(), None);
        assert_eq!(r.visible_row_at(0), None);
        r.step(10);
        r.step(-5);
        r.scroll_q16(Q16_ONE_I32 * 3);
        r.scroll_px(-42);
        assert_eq!(r.selected_index(), None);
        assert_eq!(r.offset_q16(), 0);
    }

    #[test]
    fn single_item_roller_stays_centered() {
        let mut r = Roller::new(&["ONLY"], 5, 16);
        assert_eq!(r.selected_index(), Some(0));
        assert_eq!(r.selected_str(), Some("ONLY"));
        r.step(1);
        assert_eq!(r.selected_index(), Some(0));
        r.step(-7);
        assert_eq!(r.selected_index(), Some(0));
        r.scroll_q16(Q16_ONE_I32 * 4 + Q16_HALF);
        assert_eq!(r.selected_index(), Some(0));
        assert_eq!(r.confirm(), Some(0));

        let centers = r
            .visible_rows_iter()
            .flatten()
            .filter(|row| row.is_center)
            .count();
        assert_eq!(centers, 1);
    }

    #[test]
    fn wrap_forward_and_negative_scroll_single_center() {
        let items = ["A", "B", "C", "D"];
        let mut r = Roller::new(&items, 5, 20);
        assert_eq!(r.selected_str(), Some("A"));

        // Wrap past end: 0 -> 1 -> 2 -> 3 -> 0 -> 1
        r.step(5);
        assert_eq!(r.selected_index(), Some(1));
        assert_eq!(r.selected_str(), Some("B"));

        // Negative wrap: 1 -> 0 -> 3 -> 2
        r.step(-3);
        assert_eq!(r.selected_index(), Some(2));
        assert_eq!(r.selected_str(), Some("C"));

        // Confirm records current selection
        assert_eq!(r.confirm(), Some(2));
        assert_eq!(r.confirmed_index(), Some(2));

        // Exactly one center row in visible window
        let rows: [Option<RollerRow<'_>>; 5] = [
            r.visible_row_at(0),
            r.visible_row_at(1),
            r.visible_row_at(2),
            r.visible_row_at(3),
            r.visible_row_at(4),
        ];
        assert_eq!(rows.iter().flatten().filter(|x| x.is_center).count(), 1);
        assert_eq!(rows[0].unwrap().label, "A");
        assert_eq!(rows[1].unwrap().label, "B");
        assert_eq!(rows[2].unwrap().label, "C");
        assert_eq!(rows[3].unwrap().label, "D");
        assert_eq!(rows[4].unwrap().label, "A");
    }

    #[test]
    fn non_wrapping_clamps_and_omits_out_of_range_slots() {
        let items = ["X", "Y", "Z"];
        let mut r = Roller::new(&items, 5, 16).with_wrap(false);
        r.step(-5);
        assert_eq!(r.selected_index(), Some(0));
        assert_eq!(r.visible_row_at(0), None);
        assert_eq!(r.visible_row_at(1), None);
        assert_eq!(r.visible_row_at(2).unwrap().label, "X");

        r.step(10);
        assert_eq!(r.selected_index(), Some(2));
        assert_eq!(r.visible_row_at(2).unwrap().label, "Z");
        assert_eq!(r.visible_row_at(3), None);
        assert_eq!(r.visible_row_at(4), None);
    }

    #[test]
    fn hundred_thousand_steps_no_drift_constant_size() {
        let items = ["00", "01", "02", "03", "04", "05", "06", "07", "08", "09"];
        let initial_size = core::mem::size_of::<Roller<'_>>();
        let mut r = Roller::new(&items, 5, 24);

        // 100,000 forward steps (exact multiple of len -> must return to index 0, offset 0)
        for _ in 0..100_000 {
            r.step(1);
        }
        assert_eq!(r.selected_index(), Some(0));
        assert_eq!(r.offset_q16(), 0);

        // 100,000 negative sub-row quarter-steps = -25,000 rows (exact multiple of len)
        for _ in 0..100_000 {
            r.scroll_q16(-(Q16_ONE_I32 / 4));
            assert!(r.offset_q16() >= -Q16_HALF && r.offset_q16() < Q16_HALF);
        }
        r.snap();
        assert_eq!(r.selected_index(), Some(0));
        assert_eq!(r.offset_q16(), 0);
        assert_eq!(core::mem::size_of_val(&r), initial_size);
    }
}
