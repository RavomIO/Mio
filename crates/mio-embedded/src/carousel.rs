//! Automatic carousel controller with explicit pause and user-takeover rules.
//!
//! Follows the W3C WAI-ARIA APG carousel guidance:
//! - Exposes an explicit pause/resume mechanism separated from manual navigation.
//! - Focus entering the carousel pauses auto-rotation and does not auto-resume.
//! - Reduced-motion mode or carousels with 0/1 pages never auto-rotate.

/// Reason why automatic carousel rotation is currently paused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum CarouselPauseReason {
    /// Explicitly paused by the user.
    UserPaused,
    /// Paused because keyboard/pointer focus entered the carousel.
    FocusEntered,
    /// Paused because the user manually navigated to another slide.
    ManualNavigation,
    /// Paused because the reduced-motion preference is active.
    ReducedMotion,
    /// Paused because there are fewer than two slides.
    SingleOrEmpty,
}

/// `#![no_std]`, zero-heap state machine for automatic carousel playback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct CarouselController {
    current: usize,
    page_count: usize,
    interval_ms: u32,
    elapsed_ms: u32,
    paused: bool,
    pause_reason: Option<CarouselPauseReason>,
    reduced_motion: bool,
    wrap: bool,
}

impl CarouselController {
    /// Creates a new carousel controller.
    ///
    /// Starts paused with [`CarouselPauseReason::SingleOrEmpty`] when
    /// `page_count <= 1`. Otherwise starts auto-rotating when `interval_ms > 0`.
    #[inline]
    pub const fn new(page_count: usize, interval_ms: u32) -> Self {
        let single_or_empty = page_count <= 1;
        Self {
            current: 0,
            page_count,
            interval_ms,
            elapsed_ms: 0,
            paused: single_or_empty,
            pause_reason: if single_or_empty {
                Some(CarouselPauseReason::SingleOrEmpty)
            } else {
                None
            },
            reduced_motion: false,
            wrap: true,
        }
    }

    /// Configures whether reduced-motion mode is active.
    #[inline]
    pub const fn with_reduced_motion(mut self, reduced_motion: bool) -> Self {
        self.reduced_motion = reduced_motion;
        if reduced_motion {
            self.paused = true;
            self.pause_reason = Some(CarouselPauseReason::ReducedMotion);
            self.elapsed_ms = 0;
        }
        self
    }

    /// Configures whether advancing past the last slide wraps to slide `0`.
    #[inline]
    pub const fn with_wrap(mut self, wrap: bool) -> Self {
        self.wrap = wrap;
        self
    }

    /// Zero-based index of the current slide.
    #[inline]
    pub const fn current(&self) -> usize {
        self.current
    }

    /// Total number of slides in the carousel.
    #[inline]
    pub const fn page_count(&self) -> usize {
        self.page_count
    }

    /// Auto-rotation interval in milliseconds.
    #[inline]
    pub const fn interval_ms(&self) -> u32 {
        self.interval_ms
    }

    /// Accumulated elapsed time since the last slide change in milliseconds.
    #[inline]
    pub const fn elapsed_ms(&self) -> u32 {
        self.elapsed_ms
    }

    /// Returns `true` when auto-rotation is paused.
    #[inline]
    pub const fn is_paused(&self) -> bool {
        self.paused
    }

    /// Returns the active pause reason, if paused.
    #[inline]
    pub const fn pause_reason(&self) -> Option<CarouselPauseReason> {
        self.pause_reason
    }

    /// Returns `true` when reduced-motion mode is active.
    #[inline]
    pub const fn reduced_motion(&self) -> bool {
        self.reduced_motion
    }

    /// Returns `true` only when the carousel will advance on [`Self::tick`].
    #[inline]
    pub const fn is_auto_rotating(&self) -> bool {
        !self.paused && self.page_count > 1 && !self.reduced_motion && self.interval_ms > 0
    }

    /// Updates the reduced-motion preference.
    ///
    /// Enabling reduced motion immediately pauses rotation and clears elapsed time.
    /// Disabling it never overrides user pause, focus takeover, or manual navigation.
    pub fn set_reduced_motion(&mut self, enabled: bool) {
        self.reduced_motion = enabled;
        if enabled {
            self.pause(CarouselPauseReason::ReducedMotion);
        } else if self.pause_reason == Some(CarouselPauseReason::ReducedMotion) {
            if self.page_count <= 1 {
                self.pause(CarouselPauseReason::SingleOrEmpty);
            } else {
                self.paused = false;
                self.pause_reason = None;
                self.elapsed_ms = 0;
            }
        }
    }

    /// Updates the total number of slides and clamps [`Self::current`].
    pub fn set_page_count(&mut self, page_count: usize) {
        self.page_count = page_count;
        if page_count == 0 {
            self.current = 0;
        } else if self.current >= page_count {
            self.current = page_count - 1;
        }

        if page_count <= 1 {
            self.pause(CarouselPauseReason::SingleOrEmpty);
        } else if self.pause_reason == Some(CarouselPauseReason::SingleOrEmpty) {
            if self.reduced_motion {
                self.pause(CarouselPauseReason::ReducedMotion);
            } else {
                self.paused = false;
                self.pause_reason = None;
                self.elapsed_ms = 0;
            }
        }
    }

    /// Pauses auto-rotation with the given reason and resets elapsed time.
    #[inline]
    pub fn pause(&mut self, reason: CarouselPauseReason) {
        self.paused = true;
        self.pause_reason = Some(reason);
        self.elapsed_ms = 0;
    }

    /// Records that focus entered the carousel.
    ///
    /// Per APG rules, focus takeover pauses rotation and does not self-resume.
    #[inline]
    pub fn on_focus_enter(&mut self) {
        self.pause(CarouselPauseReason::FocusEntered);
    }

    /// Records that focus left the carousel.
    ///
    /// Intentionally does not resume auto-rotation; an explicit [`Self::resume`]
    /// call is required.
    #[inline]
    pub fn on_focus_leave(&mut self) {}

    /// Explicitly resumes auto-rotation if allowed.
    ///
    /// Returns `false` if the carousel has fewer than two slides or reduced motion
    /// is enabled.
    pub fn resume(&mut self) -> bool {
        if self.page_count <= 1 {
            self.pause(CarouselPauseReason::SingleOrEmpty);
            return false;
        }
        if self.reduced_motion {
            self.pause(CarouselPauseReason::ReducedMotion);
            return false;
        }
        self.paused = false;
        self.pause_reason = None;
        self.elapsed_ms = 0;
        true
    }

    /// Manually jumps to `index` (clamped to valid bounds) and pauses rotation.
    pub fn go_to(&mut self, index: usize) {
        if self.page_count == 0 {
            self.current = 0;
        } else {
            self.current = index.min(self.page_count - 1);
        }
        self.pause(CarouselPauseReason::ManualNavigation);
    }

    /// Manually advances to the next slide and pauses rotation.
    pub fn next_manual(&mut self) {
        if self.page_count > 1 {
            self.current = self.next_index();
        }
        self.pause(CarouselPauseReason::ManualNavigation);
    }

    /// Manually moves to the previous slide and pauses rotation.
    pub fn prev_manual(&mut self) {
        if self.page_count > 1 {
            self.current = self.prev_index();
        }
        self.pause(CarouselPauseReason::ManualNavigation);
    }

    /// Advances the auto-rotation timer by `dt_ms`.
    ///
    /// Returns `true` if a timed slide change occurred. Always returns `false`
    /// while paused, in reduced-motion mode, or with fewer than two slides.
    pub fn tick(&mut self, dt_ms: u32) -> bool {
        if !self.is_auto_rotating() {
            return false;
        }
        self.elapsed_ms = self.elapsed_ms.saturating_add(dt_ms);
        if self.elapsed_ms < self.interval_ms {
            return false;
        }
        self.elapsed_ms %= self.interval_ms;
        let next = self.next_index();
        if next != self.current {
            self.current = next;
            true
        } else {
            false
        }
    }

    #[inline]
    fn next_index(&self) -> usize {
        if self.current + 1 < self.page_count {
            self.current + 1
        } else if self.wrap {
            0
        } else {
            self.current
        }
    }

    #[inline]
    fn prev_index(&self) -> usize {
        if self.current > 0 {
            self.current - 1
        } else if self.wrap {
            self.page_count - 1
        } else {
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CarouselController, CarouselPauseReason};

    #[test]
    fn auto_rotate_focus_manual_and_explicit_resume() {
        let mut c = CarouselController::new(3, 1000);
        assert_eq!(c.current(), 0);
        assert_eq!(c.page_count(), 3);
        assert!(c.is_auto_rotating());
        assert_eq!(c.pause_reason(), None);

        // Auto-rotate advances after interval.
        assert!(!c.tick(400));
        assert_eq!(c.current(), 0);
        assert!(c.tick(600));
        assert_eq!(c.current(), 1);

        // Focus entering pauses and leaving does not auto-resume.
        c.on_focus_enter();
        assert!(c.is_paused());
        assert_eq!(c.pause_reason(), Some(CarouselPauseReason::FocusEntered));
        assert!(!c.tick(5000));
        assert_eq!(c.current(), 1);

        c.on_focus_leave();
        assert!(c.is_paused());
        assert_eq!(c.pause_reason(), Some(CarouselPauseReason::FocusEntered));
        assert!(!c.tick(5000));
        assert_eq!(c.current(), 1);

        // Manual navigation updates position and records ManualNavigation pause reason.
        c.next_manual();
        assert_eq!(c.current(), 2);
        assert_eq!(c.pause_reason(), Some(CarouselPauseReason::ManualNavigation));
        assert!(!c.tick(5000));
        assert_eq!(c.current(), 2);

        // Explicit resume restarts auto-rotation and wraps from last slide to 0.
        assert!(c.resume());
        assert!(c.is_auto_rotating());
        assert_eq!(c.pause_reason(), None);
        assert!(c.tick(1000));
        assert_eq!(c.current(), 0);
    }

    #[test]
    fn paused_zero_timed_turns_and_guards() {
        // Explicit user pause prevents any timed turn.
        let mut c = CarouselController::new(4, 500);
        c.pause(CarouselPauseReason::UserPaused);
        assert_eq!(c.pause_reason(), Some(CarouselPauseReason::UserPaused));
        for _ in 0..10 {
            assert!(!c.tick(500));
        }
        assert_eq!(c.current(), 0);

        // Reduced motion never starts or resumes.
        let mut rm = CarouselController::new(3, 500).with_reduced_motion(true);
        assert!(!rm.is_auto_rotating());
        assert_eq!(rm.pause_reason(), Some(CarouselPauseReason::ReducedMotion));
        assert!(!rm.resume());
        assert!(!rm.tick(2000));
        assert_eq!(rm.current(), 0);

        // Single page and empty carousels never start or resume.
        let mut single = CarouselController::new(1, 500);
        assert!(!single.is_auto_rotating());
        assert_eq!(single.pause_reason(), Some(CarouselPauseReason::SingleOrEmpty));
        assert!(!single.resume());
        assert!(!single.tick(2000));
        assert_eq!(single.current(), 0);

        let mut empty = CarouselController::new(0, 500);
        assert!(!empty.is_auto_rotating());
        assert_eq!(empty.pause_reason(), Some(CarouselPauseReason::SingleOrEmpty));
        assert!(!empty.resume());
        assert!(!empty.tick(2000));
        assert_eq!(empty.current(), 0);
    }

    #[test]
    fn manual_navigation_wrap_and_clamp() {
        let mut c = CarouselController::new(3, 1000);
        c.prev_manual();
        assert_eq!(c.current(), 2);
        c.go_to(99);
        assert_eq!(c.current(), 2);

        let mut no_wrap = CarouselController::new(3, 1000).with_wrap(false);
        no_wrap.prev_manual();
        assert_eq!(no_wrap.current(), 0);
        no_wrap.go_to(2);
        no_wrap.next_manual();
        assert_eq!(no_wrap.current(), 2);
    }
}
