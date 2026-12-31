//! `#![no_std]` zero-heap selection indicator that follows row layout/scroll synchronously
//! and only interpolates when the selected item key changes (adapted from upstream `cpui::ui::indicator`).

use crate::IRect;
use crate::motion::Motion;

#[inline]
const fn round_f32_to_i32(v: f32) -> i32 {
    if v >= 0.0 {
        (v + 0.5) as i32
    } else {
        (v - 0.5) as i32
    }
}

#[inline]
const fn rect_to_f32(r: IRect) -> [f32; 4] {
    [r.x0 as f32, r.y0 as f32, r.width() as f32, r.height() as f32]
}

#[inline]
const fn f32_to_rect(v: [f32; 4]) -> IRect {
    IRect::new(
        round_f32_to_i32(v[0]),
        round_f32_to_i32(v[1]),
        round_f32_to_i32(v[2]),
        round_f32_to_i32(v[3]),
    )
}

/// Snapshot of a selection indicator's output for the current frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndicatorFrame {
    /// Active stable item key currently represented by the indicator.
    pub item_key: u64,
    /// Current indicator rectangle in the same coordinate space as `target_rect`.
    pub rect: IRect,
    /// Previous visible indicator rectangle if it moved or changed, for dirty-rect clearing.
    pub prev_rect: Option<IRect>,
    /// Whether the indicator is still interpolating toward `target_rect`.
    pub animating: bool,
}

/// Stateful selection indicator for a single list or menu container.
///
/// - **First selection**: snaps directly to `target_rect` (no slide-in from `(0, 0)`).
/// - **Same `item_key`**: follows layout/scroll changes synchronously with zero lag.
///   If a slide is already in flight, the container scroll delta shifts both `from` and `to`
///   so the animation continues cleanly toward the moving row.
/// - **Different `item_key`**: retargets smoothly from the currently visible rectangle.
/// - **Removal**: call [`Self::clear`] to drop the state and obtain the old region to clear.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SelectionIndicator {
    active: bool,
    item_key: u64,
    from: [f32; 4],
    to: [f32; 4],
    shown: [f32; 4],
    progress: f32,
}

impl Default for SelectionIndicator {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl SelectionIndicator {
    /// Creates an inactive selection indicator.
    #[inline]
    pub const fn new() -> Self {
        Self {
            active: false,
            item_key: 0,
            from: [0.0; 4],
            to: [0.0; 4],
            shown: [0.0; 4],
            progress: 1.0,
        }
    }

    /// Clears the active selection and returns the last visible rectangle so callers can
    /// invalidate/clear the old highlight region.
    #[inline]
    pub fn clear(&mut self) -> Option<IRect> {
        if !self.active {
            return None;
        }
        let old = f32_to_rect(self.shown);
        *self = Self::new();
        if old.is_empty() { None } else { Some(old) }
    }

    /// Returns `true` when an item is currently tracked.
    #[inline]
    pub const fn is_active(&self) -> bool {
        self.active
    }

    /// Returns the currently tracked item key, if any.
    #[inline]
    pub const fn current_key(&self) -> Option<u64> {
        if self.active {
            Some(self.item_key)
        } else {
            None
        }
    }

    /// Returns the currently visible indicator rectangle, if any.
    #[inline]
    pub const fn current_rect(&self) -> Option<IRect> {
        if self.active {
            Some(f32_to_rect(self.shown))
        } else {
            None
        }
    }

    /// Updates the indicator for the current frame.
    ///
    /// `target_rect` is the selected row's rectangle in the container's coordinate space.
    pub fn update(
        &mut self,
        item_key: u64,
        target_rect: IRect,
        dt: f32,
        motion: Motion,
    ) -> IndicatorFrame {
        let target = rect_to_f32(target_rect);

        if !self.active {
            // First selection snaps immediately.
            self.active = true;
            self.item_key = item_key;
            self.from = target;
            self.to = target;
            self.shown = target;
            self.progress = 1.0;
            return IndicatorFrame {
                item_key,
                rect: target_rect,
                prev_rect: None,
                animating: false,
            };
        }

        let old_rect = f32_to_rect(self.shown);

        if self.item_key == item_key {
            // Same row: follow layout/scroll synchronously with zero lag.
            if self.progress >= 1.0 {
                self.from = target;
                self.to = target;
                self.shown = target;
                let prev_rect = if old_rect != target_rect {
                    Some(old_rect)
                } else {
                    None
                };
                return IndicatorFrame {
                    item_key,
                    rect: target_rect,
                    prev_rect,
                    animating: false,
                };
            }

            // Still sliding toward this key: shift both endpoints by the layout delta.
            let dx = target[0] - self.to[0];
            let dy = target[1] - self.to[1];
            self.from[0] += dx;
            self.from[1] += dy;
            self.to = target;
        } else {
            // Selection changed: retarget smoothly from the currently visible rectangle.
            self.item_key = item_key;
            self.from = self.shown;
            self.to = target;
            self.progress = 0.0;
        }

        let duration = motion.seconds.max(0.0);
        if duration <= 1e-6 {
            self.progress = 1.0;
            self.shown = self.to;
        } else {
            self.progress = (self.progress + dt.max(0.0) / duration).min(1.0);
            if self.progress >= 1.0 {
                self.shown = self.to;
            } else {
                let eased = motion.easing.at(self.progress);
                for i in 0..4 {
                    self.shown[i] = self.from[i] + (self.to[i] - self.from[i]) * eased;
                }
            }
        }

        let new_rect = f32_to_rect(self.shown);
        let prev_rect = if old_rect != new_rect {
            Some(old_rect)
        } else {
            None
        };
        IndicatorFrame {
            item_key,
            rect: new_rect,
            prev_rect,
            animating: self.progress < 1.0,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct TableSlot {
    occupied: bool,
    container_key: u64,
    indicator: SelectionIndicator,
}

impl TableSlot {
    const EMPTY: Self = Self {
        occupied: false,
        container_key: 0,
        indicator: SelectionIndicator::new(),
    };
}

/// Fixed-capacity `#![no_std]` table of [`SelectionIndicator`] instances shared by lists and menus.
#[derive(Debug, Clone)]
pub struct SelectionIndicatorTable<const N: usize = 8> {
    slots: [TableSlot; N],
}

impl<const N: usize> Default for SelectionIndicatorTable<N> {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> SelectionIndicatorTable<N> {
    /// Creates an empty fixed-capacity indicator table.
    #[inline]
    pub const fn new() -> Self {
        Self {
            slots: [TableSlot::EMPTY; N],
        }
    }

    /// Updates the indicator for `container_key`, allocating a slot if space permits.
    ///
    /// If all `N` slots are full and `container_key` is not present, returns a snapped
    /// [`IndicatorFrame`] at `target_rect` without allocating.
    pub fn update(
        &mut self,
        container_key: u64,
        item_key: u64,
        target_rect: IRect,
        dt: f32,
        motion: Motion,
    ) -> IndicatorFrame {
        let mut free_idx = None;
        for (i, slot) in self.slots.iter_mut().enumerate() {
            if slot.occupied && slot.container_key == container_key {
                return slot.indicator.update(item_key, target_rect, dt, motion);
            }
            if !slot.occupied && free_idx.is_none() {
                free_idx = Some(i);
            }
        }
        if let Some(i) = free_idx {
            let slot = &mut self.slots[i];
            slot.occupied = true;
            slot.container_key = container_key;
            slot.indicator = SelectionIndicator::new();
            return slot.indicator.update(item_key, target_rect, dt, motion);
        }
        IndicatorFrame {
            item_key,
            rect: target_rect,
            prev_rect: None,
            animating: false,
        }
    }

    /// Clears and frees the indicator slot for `container_key`, returning the old visible
    /// rectangle if one was active.
    pub fn clear(&mut self, container_key: u64) -> Option<IRect> {
        for slot in &mut self.slots {
            if slot.occupied && slot.container_key == container_key {
                let old = slot.indicator.clear();
                *slot = TableSlot::EMPTY;
                return old;
            }
        }
        None
    }

    /// Looks up the indicator for `container_key`, if present.
    pub fn get(&self, container_key: u64) -> Option<&SelectionIndicator> {
        self.slots
            .iter()
            .find(|s| s.occupied && s.container_key == container_key)
            .map(|s| &s.indicator)
    }

    /// Number of currently occupied indicator slots.
    pub fn active_count(&self) -> usize {
        self.slots.iter().filter(|s| s.occupied).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_selection_snaps_without_animating() {
        let mut ind = SelectionIndicator::new();
        let target = IRect::new(4, 20, 100, 16);
        let frame = ind.update(10, target, 0.016, Motion::DEFAULT);
        assert_eq!(frame.item_key, 10);
        assert_eq!(frame.rect, target);
        assert_eq!(frame.prev_rect, None);
        assert!(!frame.animating);
    }

    #[test]
    fn scrolling_five_rows_with_same_selection_has_zero_lag() {
        let mut ind = SelectionIndicator::new();
        let row_h = 16;
        let initial = IRect::new(0, 5 * row_h, 120, row_h);
        ind.update(42, initial, 0.0, Motion::DEFAULT);

        // Scroll 5 rows upward while keeping item_key == 42.
        for step in 1..=5 {
            let scrolled = IRect::new(0, (5 - step) * row_h, 120, row_h);
            let frame = ind.update(42, scrolled, 0.016, Motion::DEFAULT);
            assert_eq!(frame.item_key, 42);
            assert_eq!(frame.rect, scrolled);
            assert!(!frame.animating);
            assert_eq!(frame.prev_rect, Some(IRect::new(0, (6 - step) * row_h, 120, row_h)));
        }
    }

    #[test]
    fn rapid_switch_while_scrolling_and_delete_current() {
        let mut table: SelectionIndicatorTable<4> = SelectionIndicatorTable::new();
        let list_key = 0x1001;
        let r0 = IRect::new(0, 0, 100, 16);
        let r1 = IRect::new(0, 16, 100, 16);
        let r2 = IRect::new(0, 32, 100, 16);

        // Initial selection on item 1.
        table.update(list_key, 1, r0, 0.0, Motion::DEFAULT);

        // Switch to item 2 (starts animating from r0 to r1).
        let mid = table.update(list_key, 2, r1, 0.03, Motion::DEFAULT);
        assert_eq!(mid.item_key, 2);
        assert!(mid.animating);
        assert!(mid.rect.y0 > r0.y0 && mid.rect.y0 < r1.y0);

        // Scroll by -8px and rapidly switch to item 3 from the visible position.
        let r2_scrolled = IRect::new(0, r2.y0 - 8, 100, 16);
        let switch = table.update(list_key, 3, r2_scrolled, 0.016, Motion::DEFAULT);
        assert_eq!(switch.item_key, 3);
        assert!(switch.animating);
        assert_eq!(switch.prev_rect, Some(mid.rect));

        // Finish sliding to item 3.
        let settled = table.update(list_key, 3, r2_scrolled, 1.0, Motion::DEFAULT);
        assert_eq!(settled.item_key, 3);
        assert_eq!(settled.rect, r2_scrolled);
        assert!(!settled.animating);

        // Delete current item: clear returns the old rect to erase and frees the slot.
        let cleared = table.clear(list_key);
        assert_eq!(cleared, Some(r2_scrolled));
        assert_eq!(table.active_count(), 0);
        assert_eq!(table.get(list_key), None);
    }

    #[test]
    fn in_flight_slide_tracks_scroll_delta_of_same_target_key() {
        let mut ind = SelectionIndicator::new();
        ind.update(1, IRect::new(0, 0, 100, 16), 0.0, Motion::DEFAULT);

        // Begin sliding to item 2 at y=32.
        let f1 = ind.update(2, IRect::new(0, 32, 100, 16), 0.06, Motion::DEFAULT);
        assert!(f1.animating);

        // Container scrolls down by -16px while still sliding to item 2 (now at y=16).
        let f2 = ind.update(2, IRect::new(0, 16, 100, 16), 0.06, Motion::DEFAULT);
        assert_eq!(f2.item_key, 2);
        // On settle, final position must be the scrolled target y=16.
        assert_eq!(f2.rect, IRect::new(0, 16, 100, 16));
        assert!(!f2.animating);
    }
}
