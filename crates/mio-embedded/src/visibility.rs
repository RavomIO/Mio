//! Effective-visibility gating for opt-in visual computations.
//!
//! Inspired by Godot's `VisibleOnScreenEnabler2D`, this module lets widgets
//! suspend non-essential visual processing (such as spectrum analysis or
//! decorative animations) when their bounds fall outside the effective
//! ancestor clip intersection or when a parent container is hidden.
//!
//! Sensor acquisition, safety alerts, and business state updates are never
//! gated by visibility. Use [`LatestValueSlot`] when visual code should
//! consume only the newest business value upon re-entering the viewport
//! without replaying offscreen backlog.

use crate::IRect;

/// Transition emitted when an opted-in visual computation enters or leaves
/// the effective visible region.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum VisibilityEvent {
    /// Target became visible inside the effective clip and parent visibility.
    Entered,
    /// Target left the effective clip or an ancestor became hidden.
    Exited,
}

/// Effective visibility scope derived from ancestor clip intersections and
/// container visibility flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct VisibilityScope {
    clip: IRect,
    visible: bool,
}

impl VisibilityScope {
    /// Creates a root scope covering `viewport`.
    #[inline]
    pub const fn root(viewport: IRect) -> Self {
        Self {
            clip: viewport,
            visible: !viewport.is_empty(),
        }
    }

    /// Creates a hidden scope whose descendants are never visible.
    #[inline]
    pub const fn hidden() -> Self {
        Self {
            clip: IRect::EMPTY,
            visible: false,
        }
    }

    /// Returns a child scope intersected with `rect`.
    #[inline]
    pub const fn intersect_clip(&self, rect: IRect) -> Self {
        if !self.visible {
            return Self::hidden();
        }
        let next = self.clip.intersect(rect);
        Self {
            clip: next,
            visible: !next.is_empty(),
        }
    }

    /// Returns a child scope with parent visibility multiplied by `is_visible`.
    #[inline]
    pub const fn with_visible(&self, is_visible: bool) -> Self {
        if self.visible && is_visible {
            *self
        } else {
            Self::hidden()
        }
    }

    /// Returns the effective clip rectangle.
    #[inline]
    pub const fn clip(&self) -> IRect {
        self.clip
    }

    /// Returns whether this scope itself can contain any visible pixels.
    #[inline]
    pub const fn is_visible(&self) -> bool {
        self.visible && !self.clip.is_empty()
    }

    /// Returns whether `target` intersects the effective visible region.
    #[inline]
    pub const fn is_rect_visible(&self, target: IRect) -> bool {
        if !self.visible {
            return false;
        }
        !self.clip.intersect(target).is_empty()
    }
}

/// Tracks active/suspended state for a single opt-in visual computation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct VisualComputeGate {
    active: bool,
}

impl VisualComputeGate {
    /// Creates a gate starting in the suspended state.
    #[inline]
    pub const fn new() -> Self {
        Self { active: false }
    }

    /// Returns whether the gated visual computation is currently active.
    #[inline]
    pub const fn is_active(&self) -> bool {
        self.active
    }

    /// Updates visibility against `scope` and `bounds`, returning an event
    /// only when the effective state transitions.
    #[inline]
    pub fn update(&mut self, scope: &VisibilityScope, bounds: IRect) -> Option<VisibilityEvent> {
        let now_visible = scope.is_rect_visible(bounds);
        if now_visible == self.active {
            return None;
        }
        self.active = now_visible;
        if now_visible {
            Some(VisibilityEvent::Entered)
        } else {
            Some(VisibilityEvent::Exited)
        }
    }

    /// Updates visibility and runs `f` only while the target is visible.
    #[inline]
    pub fn run_if_visible<F>(
        &mut self,
        scope: &VisibilityScope,
        bounds: IRect,
        f: F,
    ) -> Option<VisibilityEvent>
    where
        F: FnOnce(),
    {
        let event = self.update(scope, bounds);
        if self.active {
            f();
        }
        event
    }
}

/// Latest-value mailbox bridging continuous business updates with gated
/// visual computations.
///
/// Business updates always overwrite the stored value. Visual consumers call
/// [`take_visual_update`](Self::take_visual_update) so that re-entering the
/// viewport renders only the newest value without replaying offscreen backlog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct LatestValueSlot<T: Copy> {
    latest: T,
    dirty: bool,
}

impl<T: Copy> LatestValueSlot<T> {
    /// Creates a slot initialized with `initial` and marked clean.
    #[inline]
    pub const fn new(initial: T) -> Self {
        Self {
            latest: initial,
            dirty: false,
        }
    }

    /// Records a new business/sensor value regardless of visibility.
    #[inline]
    pub fn push_business_data(&mut self, value: T) {
        self.latest = value;
        self.dirty = true;
    }

    /// Returns the latest business/sensor value regardless of visibility.
    #[inline]
    pub const fn latest(&self) -> T {
        self.latest
    }

    /// Returns the newest pending value for visual computation when `active`.
    ///
    /// While `active` is `false`, returns `None` and preserves the pending
    /// latest value so the first frame back on screen consumes it immediately.
    #[inline]
    pub fn take_visual_update(&mut self, active: bool) -> Option<T> {
        if active && self.dirty {
            self.dirty = false;
            Some(self.latest)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suspend_and_resume_on_scroll() {
        let viewport = VisibilityScope::root(IRect::new(0, 0, 128, 64));
        let mut gate = VisualComputeGate::new();
        let mut compute_count = 0u32;

        let mut step = |scroll_y: i32, count: &mut u32| {
            let widget = IRect::new(8, 20 - scroll_y, 64, 24);
            gate.run_if_visible(&viewport, widget, || *count += 1)
        };

        assert_eq!(step(0, &mut compute_count), Some(VisibilityEvent::Entered));
        assert_eq!(step(10, &mut compute_count), None);
        assert_eq!(compute_count, 2);

        // Scroll completely above viewport.
        assert_eq!(step(50, &mut compute_count), Some(VisibilityEvent::Exited));
        assert_eq!(step(80, &mut compute_count), None);
        assert_eq!(compute_count, 2);

        // Scroll back into viewport.
        assert_eq!(step(10, &mut compute_count), Some(VisibilityEvent::Entered));
        assert_eq!(compute_count, 3);
    }

    #[test]
    fn suspend_on_hidden_parent_and_clip_change() {
        let root = VisibilityScope::root(IRect::new(0, 0, 128, 64));
        let widget = IRect::new(40, 20, 30, 20);
        let mut gate = VisualComputeGate::new();
        let mut compute_count = 0u32;

        assert_eq!(
            gate.run_if_visible(&root, widget, || compute_count += 1),
            Some(VisibilityEvent::Entered)
        );
        assert_eq!(compute_count, 1);

        // Hide parent container.
        let hidden_parent = root.with_visible(false);
        assert_eq!(
            gate.run_if_visible(&hidden_parent, widget, || compute_count += 1),
            Some(VisibilityEvent::Exited)
        );
        assert_eq!(compute_count, 1);

        // Show parent again, but narrow ancestor clip so widget is outside.
        let narrow_clip = root.with_visible(true).intersect_clip(IRect::new(0, 0, 32, 64));
        assert_eq!(
            gate.run_if_visible(&narrow_clip, widget, || compute_count += 1),
            None
        );
        assert_eq!(compute_count, 1);

        // Expand ancestor clip to intersect widget.
        let wide_clip = root.with_visible(true).intersect_clip(IRect::new(0, 0, 50, 64));
        assert_eq!(
            gate.run_if_visible(&wide_clip, widget, || compute_count += 1),
            Some(VisibilityEvent::Entered)
        );
        assert_eq!(compute_count, 2);
    }

    #[test]
    fn offscreen_updates_keep_latest_without_replay() {
        let viewport = VisibilityScope::root(IRect::new(0, 0, 128, 64));
        let offscreen = IRect::new(200, 0, 32, 32);
        let onscreen = IRect::new(10, 10, 32, 32);

        let mut gate = VisualComputeGate::new();
        let mut slot = LatestValueSlot::new(0i32);
        let mut rendered = 0i32;
        let mut compute_count = 0u32;

        // Offscreen: business data keeps updating, visual compute does not run.
        for sample in 1..=5 {
            slot.push_business_data(sample);
            gate.update(&viewport, offscreen);
            if let Some(v) = slot.take_visual_update(gate.is_active()) {
                rendered = v;
                compute_count += 1;
            }
        }
        assert_eq!(slot.latest(), 5);
        assert_eq!(rendered, 0);
        assert_eq!(compute_count, 0);

        // Re-enter viewport: first frame shows only latest value (5), no replay.
        assert_eq!(gate.update(&viewport, onscreen), Some(VisibilityEvent::Entered));
        if let Some(v) = slot.take_visual_update(gate.is_active()) {
            rendered = v;
            compute_count += 1;
        }
        assert_eq!(rendered, 5);
        assert_eq!(compute_count, 1);

        // Next frame without new business data does not re-run visual update.
        assert_eq!(slot.take_visual_update(gate.is_active()), None);
        assert_eq!(compute_count, 1);
    }
}
