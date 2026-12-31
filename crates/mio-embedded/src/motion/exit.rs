//! Zero-heap exit-visibility retainer mirroring Jetpack Compose `AnimatedVisibility`.
//!
//! Keeps an overlay, toast, or dialog's visual state alive until every registered exit
//! transition finishes, while revoking business hit-testing immediately upon dismissal.

/// Lifecycle phase of a widget whose visual state outlives dismissal during exit transitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ExitPhase {
    /// Dismissed and all exit transitions completed; visual state has been released.
    #[default]
    Hidden,
    /// Active and interactive (hit-testing enabled, visual state retained).
    Visible,
    /// Dismissed (hit-testing immediately revoked) while registered exit transitions complete.
    Exiting,
}

/// Fixed-capacity exit-visibility coordinator for overlays and notification items.
///
/// Register up to `N` concurrent exit transitions (for example, slide `80 ms` and fade `160 ms`).
/// Calling [`Self::set_open`] with `false` immediately revokes [`Self::is_hit_testable`] while
/// keeping [`Self::should_render`] `true` until all registered transitions reach `0 ms` remaining.
///
/// Distinct from list structural animations (#182).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExitVisibility<const N: usize = 4> {
    phase: ExitPhase,
    durations_ms: [u32; N],
    remaining_ms: [u32; N],
    registered: [bool; N],
    release_count: u32,
}

impl<const N: usize> Default for ExitVisibility<N> {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> ExitVisibility<N> {
    /// Creates a new hidden [`ExitVisibility`] with no registered transitions.
    #[inline]
    pub const fn new() -> Self {
        Self {
            phase: ExitPhase::Hidden,
            durations_ms: [0; N],
            remaining_ms: [0; N],
            registered: [false; N],
            release_count: 0,
        }
    }

    /// Registers or updates an exit transition slot with the given duration in milliseconds.
    ///
    /// Slots outside `0..N` are ignored and return `false`.
    #[inline]
    pub fn register_exit(&mut self, slot: usize, duration_ms: u32) -> bool {
        if slot >= N {
            return false;
        }
        self.registered[slot] = true;
        self.durations_ms[slot] = duration_ms;
        if self.phase == ExitPhase::Exiting {
            self.remaining_ms[slot] = duration_ms;
        }
        true
    }

    /// Unregisters an exit transition slot.
    ///
    /// If currently [`ExitPhase::Exiting`] and no remaining transitions are active, visual state
    /// is released immediately.
    #[inline]
    pub fn unregister_exit(&mut self, slot: usize) -> bool {
        if slot >= N {
            return false;
        }
        self.registered[slot] = false;
        self.durations_ms[slot] = 0;
        self.remaining_ms[slot] = 0;
        if self.phase == ExitPhase::Exiting && !self.has_pending_exit() {
            self.release();
        }
        true
    }

    /// Current lifecycle phase.
    #[inline]
    pub const fn phase(&self) -> ExitPhase {
        self.phase
    }

    /// Returns `true` when the widget should still be drawn (`Visible` or `Exiting`).
    #[inline]
    pub const fn should_render(&self) -> bool {
        matches!(self.phase, ExitPhase::Visible | ExitPhase::Exiting)
    }

    /// Returns `true` when business hit-testing is allowed (`Visible` only).
    ///
    /// Immediately becomes `false` on dismissal so exiting overlays never receive ghost clicks.
    #[inline]
    pub const fn is_hit_testable(&self) -> bool {
        matches!(self.phase, ExitPhase::Visible)
    }

    /// Total number of times visual state was released (for lifecycle/test assertions).
    #[inline]
    pub const fn release_count(&self) -> u32 {
        self.release_count
    }

    /// Remaining time in milliseconds for a transition slot (`0` if not active or out of bounds).
    #[inline]
    pub fn remaining_ms(&self, slot: usize) -> u32 {
        if slot < N { self.remaining_ms[slot] } else { 0 }
    }

    /// Updates open/closed state.
    ///
    /// - `set_open(true)`: cancels any in-flight exit and enters [`ExitPhase::Visible`].
    /// - `set_open(false)`: immediately revokes hit-testing. If any registered transition has
    ///   non-zero duration, enters [`ExitPhase::Exiting`]; otherwise releases immediately.
    ///
    /// Returns `true` if visual state was released synchronously by this call (zero-duration exit).
    pub fn set_open(&mut self, open: bool) -> bool {
        if open {
            self.phase = ExitPhase::Visible;
            self.remaining_ms = [0; N];
            return false;
        }

        match self.phase {
            ExitPhase::Hidden => false,
            ExitPhase::Exiting => false,
            ExitPhase::Visible => {
                let mut any_pending = false;
                let mut i = 0;
                while i < N {
                    if self.registered[i] && self.durations_ms[i] > 0 {
                        self.remaining_ms[i] = self.durations_ms[i];
                        any_pending = true;
                    } else {
                        self.remaining_ms[i] = 0;
                    }
                    i += 1;
                }
                if any_pending {
                    self.phase = ExitPhase::Exiting;
                    false
                } else {
                    self.release();
                    true
                }
            }
        }
    }

    /// Advances all active exit transitions by `dt_ms` milliseconds.
    ///
    /// Returns `true` on the exact tick when the last pending transition completes and visual
    /// state is released.
    pub fn tick(&mut self, dt_ms: u32) -> bool {
        if self.phase != ExitPhase::Exiting {
            return false;
        }
        let mut any_pending = false;
        let mut i = 0;
        while i < N {
            if self.registered[i] && self.remaining_ms[i] > 0 {
                self.remaining_ms[i] = self.remaining_ms[i].saturating_sub(dt_ms);
                if self.remaining_ms[i] > 0 {
                    any_pending = true;
                }
            }
            i += 1;
        }
        if !any_pending {
            self.release();
            true
        } else {
            false
        }
    }

    /// Immediately destroys this visibility state (e.g. when the parent container is torn down).
    ///
    /// Revokes hit-testing and releases visual state at most once; subsequent calls are no-ops.
    /// Returns `true` if visual state was released by this call.
    pub fn destroy(&mut self) -> bool {
        self.remaining_ms = [0; N];
        if self.phase == ExitPhase::Hidden {
            return false;
        }
        self.release();
        true
    }

    #[inline]
    fn has_pending_exit(&self) -> bool {
        let mut i = 0;
        while i < N {
            if self.registered[i] && self.remaining_ms[i] > 0 {
                return true;
            }
            i += 1;
        }
        false
    }

    #[inline]
    fn release(&mut self) {
        self.phase = ExitPhase::Hidden;
        self.remaining_ms = [0; N];
        self.release_count = self.release_count.saturating_add(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_for_longest_exit_transition() {
        let mut vis = ExitVisibility::<4>::new();
        assert!(vis.register_exit(0, 80)); // slide
        assert!(vis.register_exit(1, 160)); // fade

        assert!(!vis.set_open(true));
        assert_eq!(vis.phase(), ExitPhase::Visible);
        assert!(vis.should_render());
        assert!(vis.is_hit_testable());

        // Closing immediately revokes hit-testing while keeping visual state alive.
        assert!(!vis.set_open(false));
        assert_eq!(vis.phase(), ExitPhase::Exiting);
        assert!(vis.should_render());
        assert!(!vis.is_hit_testable());
        assert_eq!(vis.release_count(), 0);

        // At 80 ms, slide is done but fade still has 80 ms left: must NOT release early.
        assert!(!vis.tick(80));
        assert_eq!(vis.remaining_ms(0), 0);
        assert_eq!(vis.remaining_ms(1), 80);
        assert_eq!(vis.phase(), ExitPhase::Exiting);
        assert!(vis.should_render());
        assert!(!vis.is_hit_testable());
        assert_eq!(vis.release_count(), 0);

        // At 160 ms, all registered transitions finished: release exactly once.
        assert!(vis.tick(80));
        assert_eq!(vis.phase(), ExitPhase::Hidden);
        assert!(!vis.should_render());
        assert!(!vis.is_hit_testable());
        assert_eq!(vis.release_count(), 1);

        // Further ticks do not double-release.
        assert!(!vis.tick(100));
        assert_eq!(vis.release_count(), 1);
    }

    #[test]
    fn reopen_after_close_cancels_exit_without_release() {
        let mut vis = ExitVisibility::<2>::new();
        vis.register_exit(0, 120);
        vis.set_open(true);
        assert!(!vis.set_open(false));
        assert!(!vis.tick(50));
        assert_eq!(vis.phase(), ExitPhase::Exiting);

        // Re-open mid-exit cancels release and restores hit-testing.
        assert!(!vis.set_open(true));
        assert_eq!(vis.phase(), ExitPhase::Visible);
        assert!(vis.is_hit_testable());
        assert_eq!(vis.remaining_ms(0), 0);
        assert_eq!(vis.release_count(), 0);

        // Ticking while visible does not release.
        assert!(!vis.tick(200));
        assert_eq!(vis.phase(), ExitPhase::Visible);
        assert_eq!(vis.release_count(), 0);
    }

    #[test]
    fn zero_duration_exit_releases_immediately_once() {
        let mut vis = ExitVisibility::<2>::new();
        vis.register_exit(0, 0);
        vis.set_open(true);
        assert!(vis.set_open(false));
        assert_eq!(vis.phase(), ExitPhase::Hidden);
        assert!(!vis.should_render());
        assert!(!vis.is_hit_testable());
        assert_eq!(vis.release_count(), 1);

        // Repeated close or tick never double-releases.
        assert!(!vis.set_open(false));
        assert!(!vis.tick(16));
        assert_eq!(vis.release_count(), 1);
    }

    #[test]
    fn parent_destroy_never_double_releases_or_accepts_clicks() {
        let mut vis = ExitVisibility::<2>::new();
        vis.register_exit(0, 160);
        vis.set_open(true);
        assert!(!vis.set_open(false));
        assert!(!vis.is_hit_testable());

        // Parent teardown during exit releases once.
        assert!(vis.destroy());
        assert_eq!(vis.phase(), ExitPhase::Hidden);
        assert!(!vis.should_render());
        assert!(!vis.is_hit_testable());
        assert_eq!(vis.release_count(), 1);

        // Repeated destroy and ticks are no-ops.
        assert!(!vis.destroy());
        assert!(!vis.tick(200));
        assert_eq!(vis.release_count(), 1);
    }
}
