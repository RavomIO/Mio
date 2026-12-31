//! Nested scroll axis locking and boundary remainder handoff.
//!
//! Designed for `#![no_std]` zero-heap embedded UIs where a horizontal picker
//! or pager contains a vertical scrollable list. A drag must cross a pixel
//! threshold before locking to a single axis (`Horizontal` or `Vertical`).
//! Once locked:
//! - Direction reversals stay on the locked axis for the rest of the gesture.
//! - Unconsumed displacement when a child container hits its boundary is
//!   handed off to the parent container without exceeding the input delta.
//! - Releasing a pointer after a drag never emits a spurious click event.

/// Locked scroll axis for an active pointer gesture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ScrollAxis {
    /// Drag threshold has not been crossed yet.
    #[default]
    None,
    /// Gesture is locked to horizontal movement (parent picker/pager).
    Horizontal,
    /// Gesture is locked to vertical movement (child list).
    Vertical,
}

/// Clamped scroll offset and maximum scroll extent for a single container.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ScrollBounds {
    /// Current scroll offset in pixels, always within `0..=max_offset`.
    pub offset: i32,
    /// Maximum scroll offset in pixels (`>= 0`).
    pub max_offset: i32,
}

impl ScrollBounds {
    /// Creates clamped scroll bounds.
    #[inline]
    pub const fn new(offset: i32, max_offset: i32) -> Self {
        let max_offset = if max_offset < 0 { 0 } else { max_offset };
        let offset = if offset < 0 {
            0
        } else if offset > max_offset {
            max_offset
        } else {
            offset
        };
        Self { offset, max_offset }
    }

    /// Returns `true` when scrolled to the start boundary (`offset == 0`).
    #[inline]
    pub const fn at_start(self) -> bool {
        self.offset == 0
    }

    /// Returns `true` when scrolled to the end boundary (`offset == max_offset`).
    #[inline]
    pub const fn at_end(self) -> bool {
        self.offset >= self.max_offset
    }

    /// Applies `delta` pixels, returning `(consumed, remaining)`.
    ///
    /// Guarantees `consumed + remaining == delta` and `offset` stays in
    /// `0..=max_offset`.
    #[inline]
    pub fn apply_delta(&mut self, delta: i32) -> (i32, i32) {
        let target = self.offset.saturating_add(delta);
        let clamped = target.clamp(0, self.max_offset);
        let consumed = clamped - self.offset;
        let remaining = delta - consumed;
        self.offset = clamped;
        (consumed, remaining)
    }
}

/// Configuration for [`NestedScrollTracker`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct NestedScrollConfig {
    /// Minimum cumulative displacement (in pixels) before locking an axis.
    pub drag_threshold: i32,
}

impl Default for NestedScrollConfig {
    #[inline]
    fn default() -> Self {
        Self { drag_threshold: 8 }
    }
}

impl NestedScrollConfig {
    /// Creates a config with a non-negative drag threshold.
    #[inline]
    pub const fn new(drag_threshold: i32) -> Self {
        let drag_threshold = if drag_threshold < 0 {
            0
        } else {
            drag_threshold
        };
        Self { drag_threshold }
    }
}

/// Result of a pointer move or release processed by [`NestedScrollTracker`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct DragOutcome {
    /// Current locked axis (`ScrollAxis::None` while below threshold).
    pub axis: ScrollAxis,
    /// `true` once the drag threshold has been crossed in this gesture.
    pub is_dragging: bool,
    /// Vertical pixels consumed by the child container this step.
    pub child_consumed_y: i32,
    /// Pixels consumed by the parent container this step (direct horizontal
    /// drag or unconsumed vertical remainder handed off at child boundary).
    pub parent_consumed: i32,
    /// Unconsumed pixels remaining after both child and parent.
    pub remaining: i32,
    /// `true` only on `pointer_up` when the gesture never crossed the drag threshold.
    pub emit_click: bool,
}

/// Zero-heap tracker for a horizontal parent container hosting a vertical child list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct NestedScrollTracker {
    config: NestedScrollConfig,
    active: bool,
    dragged: bool,
    axis: ScrollAxis,
    start_x: i32,
    start_y: i32,
    last_x: i32,
    last_y: i32,
}

impl Default for NestedScrollTracker {
    #[inline]
    fn default() -> Self {
        Self::new(NestedScrollConfig::default())
    }
}

impl NestedScrollTracker {
    /// Creates a new tracker with the given configuration.
    #[inline]
    pub const fn new(config: NestedScrollConfig) -> Self {
        Self {
            config,
            active: false,
            dragged: false,
            axis: ScrollAxis::None,
            start_x: 0,
            start_y: 0,
            last_x: 0,
            last_y: 0,
        }
    }

    /// Currently locked axis.
    #[inline]
    pub const fn axis(&self) -> ScrollAxis {
        self.axis
    }

    /// Whether a pointer gesture is currently active.
    #[inline]
    pub const fn is_active(&self) -> bool {
        self.active
    }

    /// Whether the active gesture has crossed the drag threshold.
    #[inline]
    pub const fn is_dragging(&self) -> bool {
        self.dragged
    }

    /// Begins a new pointer gesture at `(x, y)`.
    #[inline]
    pub fn pointer_down(&mut self, x: i32, y: i32) {
        self.active = true;
        self.dragged = false;
        self.axis = ScrollAxis::None;
        self.start_x = x;
        self.start_y = y;
        self.last_x = x;
        self.last_y = y;
    }

    /// Processes a pointer move to `(x, y)`.
    ///
    /// - Before crossing `drag_threshold`, no container scrolls.
    /// - On crossing `drag_threshold`, locks to `Horizontal` when
    ///   `|cum_dx| >= |cum_dy|`, otherwise `Vertical`.
    /// - Once locked to `Vertical`, consumes `dy` in `child_v` first and hands
    ///   off any unconsumed remainder to `parent_h`.
    /// - Once locked to `Horizontal`, consumes `dx` in `parent_h`.
    /// - Direction reversals keep the locked axis for the rest of the gesture.
    pub fn pointer_move(
        &mut self,
        x: i32,
        y: i32,
        parent_h: &mut ScrollBounds,
        child_v: &mut ScrollBounds,
    ) -> DragOutcome {
        if !self.active {
            return DragOutcome::default();
        }

        let dx = x.saturating_sub(self.last_x);
        let dy = y.saturating_sub(self.last_y);
        self.last_x = x;
        self.last_y = y;

        if self.axis == ScrollAxis::None {
            let cum_dx = x.saturating_sub(self.start_x).unsigned_abs();
            let cum_dy = y.saturating_sub(self.start_y).unsigned_abs();
            let threshold = self.config.drag_threshold.unsigned_abs();
            if cum_dx < threshold && cum_dy < threshold {
                return DragOutcome::default();
            }
            self.dragged = true;
            self.axis = if cum_dx >= cum_dy {
                ScrollAxis::Horizontal
            } else {
                ScrollAxis::Vertical
            };
        }

        match self.axis {
            ScrollAxis::Horizontal => {
                let (parent_consumed, remaining) = parent_h.apply_delta(dx);
                DragOutcome {
                    axis: ScrollAxis::Horizontal,
                    is_dragging: true,
                    child_consumed_y: 0,
                    parent_consumed,
                    remaining,
                    emit_click: false,
                }
            }
            ScrollAxis::Vertical => {
                let (child_consumed_y, rem_y) = child_v.apply_delta(dy);
                let (parent_consumed, remaining) = if rem_y != 0 {
                    parent_h.apply_delta(rem_y)
                } else {
                    (0, 0)
                };
                DragOutcome {
                    axis: ScrollAxis::Vertical,
                    is_dragging: true,
                    child_consumed_y,
                    parent_consumed,
                    remaining,
                    emit_click: false,
                }
            }
            ScrollAxis::None => DragOutcome::default(),
        }
    }

    /// Ends the current pointer gesture.
    ///
    /// `emit_click` is `true` only when the gesture was active and never
    /// crossed the drag threshold.
    #[inline]
    pub fn pointer_up(&mut self) -> DragOutcome {
        let emit_click = self.active && !self.dragged;
        let axis = self.axis;
        let is_dragging = self.dragged;
        self.active = false;
        self.dragged = false;
        self.axis = ScrollAxis::None;
        DragOutcome {
            axis,
            is_dragging,
            child_consumed_y: 0,
            parent_consumed: 0,
            remaining: 0,
            emit_click,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tap_within_threshold_emits_click_without_scrolling() {
        let mut tracker = NestedScrollTracker::new(NestedScrollConfig::new(8));
        let mut parent = ScrollBounds::new(0, 100);
        let mut child = ScrollBounds::new(0, 100);

        tracker.pointer_down(10, 10);
        let m = tracker.pointer_move(14, 15, &mut parent, &mut child);
        assert_eq!(m.axis, ScrollAxis::None);
        assert!(!m.is_dragging);
        assert_eq!(m.child_consumed_y, 0);
        assert_eq!(m.parent_consumed, 0);
        assert_eq!(parent.offset, 0);
        assert_eq!(child.offset, 0);

        let up = tracker.pointer_up();
        assert!(up.emit_click);
        assert!(!up.is_dragging);
    }

    #[test]
    fn diagonal_drag_locks_dominant_axis_and_suppresses_click() {
        let mut tracker = NestedScrollTracker::new(NestedScrollConfig::new(8));
        let mut parent = ScrollBounds::new(10, 100);
        let mut child = ScrollBounds::new(10, 100);

        // Dominant horizontal diagonal drag (dx=12, dy=9).
        tracker.pointer_down(0, 0);
        let m = tracker.pointer_move(12, 9, &mut parent, &mut child);
        assert_eq!(m.axis, ScrollAxis::Horizontal);
        assert!(m.is_dragging);
        assert_eq!(m.parent_consumed, 12);
        assert_eq!(m.child_consumed_y, 0);
        assert_eq!(m.remaining, 0);
        assert_eq!(parent.offset, 22);
        assert_eq!(child.offset, 10);

        // Subsequent vertical movement stays locked to Horizontal.
        let m2 = tracker.pointer_move(15, 40, &mut parent, &mut child);
        assert_eq!(m2.axis, ScrollAxis::Horizontal);
        assert_eq!(m2.parent_consumed, 3);
        assert_eq!(m2.child_consumed_y, 0);
        assert_eq!(parent.offset, 25);
        assert_eq!(child.offset, 10);

        let up = tracker.pointer_up();
        assert!(!up.emit_click);
        assert!(up.is_dragging);
    }

    #[test]
    fn direction_reversal_keeps_axis_lock() {
        let mut tracker = NestedScrollTracker::new(NestedScrollConfig::new(6));
        let mut parent = ScrollBounds::new(0, 100);
        let mut child = ScrollBounds::new(20, 100);

        tracker.pointer_down(50, 50);
        let down = tracker.pointer_move(52, 62, &mut parent, &mut child);
        assert_eq!(down.axis, ScrollAxis::Vertical);
        assert_eq!(down.child_consumed_y, 12);
        assert_eq!(child.offset, 32);

        // Reverse direction strongly up and slightly sideways.
        let rev = tracker.pointer_move(70, 52, &mut parent, &mut child);
        assert_eq!(rev.axis, ScrollAxis::Vertical);
        assert_eq!(rev.child_consumed_y, -10);
        assert_eq!(rev.parent_consumed, 0);
        assert_eq!(child.offset, 22);
        assert_eq!(parent.offset, 0);

        assert!(!tracker.pointer_up().emit_click);
    }

    #[test]
    fn child_boundary_hands_off_remainder_to_parent_without_exceeding_input() {
        let mut tracker = NestedScrollTracker::new(NestedScrollConfig::new(5));
        let mut parent = ScrollBounds::new(0, 50);
        let mut child = ScrollBounds::new(90, 100);

        tracker.pointer_down(0, 0);
        let delta_y = 25;
        let m = tracker.pointer_move(0, delta_y, &mut parent, &mut child);
        assert_eq!(m.axis, ScrollAxis::Vertical);
        assert_eq!(m.child_consumed_y, 10);
        assert_eq!(m.parent_consumed, 15);
        assert_eq!(m.remaining, 0);
        assert_eq!(child.offset, 100);
        assert_eq!(parent.offset, 15);
        assert_eq!(m.child_consumed_y + m.parent_consumed + m.remaining, delta_y);
        assert!(
            m.child_consumed_y.unsigned_abs() + m.parent_consumed.unsigned_abs()
                <= delta_y.unsigned_abs()
        );

        // Push further past both child and parent boundaries.
        let delta_y2 = 60;
        let m2 = tracker.pointer_move(0, delta_y + delta_y2, &mut parent, &mut child);
        assert_eq!(m2.child_consumed_y, 0);
        assert_eq!(m2.parent_consumed, 35);
        assert_eq!(m2.remaining, 25);
        assert_eq!(child.offset, 100);
        assert_eq!(parent.offset, 50);
        assert_eq!(
            m2.child_consumed_y + m2.parent_consumed + m2.remaining,
            delta_y2
        );
        assert!(
            m2.child_consumed_y.unsigned_abs() + m2.parent_consumed.unsigned_abs()
                <= delta_y2.unsigned_abs()
        );

        assert!(!tracker.pointer_up().emit_click);
    }
}
