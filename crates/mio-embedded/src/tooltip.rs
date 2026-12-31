//! Single active tooltip slot with initial delay, warm-switch delay, and grace period.
//!
//! Designed for narrow embedded displays with encoder focus or pointer hover.
//! Uses `u32` monotonic millisecond timestamps with wrapping subtraction so
//! timer wraparound never leaves stale tooltips or triggers periodic redraws.

/// Timing configuration for [`TooltipSlot`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct TooltipConfig {
    /// Delay before showing the first tooltip from a cold idle state.
    pub initial_delay_ms: u32,
    /// Shorter delay when switching targets while already visible or inside the grace period.
    pub warm_delay_ms: u32,
    /// Window after hiding a tooltip during which the next focus/hover still uses `warm_delay_ms`.
    pub grace_period_ms: u32,
}

impl Default for TooltipConfig {
    fn default() -> Self {
        Self {
            initial_delay_ms: 500,
            warm_delay_ms: 100,
            grace_period_ms: 300,
        }
    }
}

/// Result of advancing a [`TooltipSlot`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct TooltipUpdate {
    /// Currently visible tooltip target ID, if any.
    pub visible: Option<u32>,
    /// `true` only when `visible` changed during this call.
    pub changed: bool,
    /// Monotonic timestamp (ms) when the next transition is due, if a timer is active.
    pub next_deadline_ms: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
enum TooltipState {
    Idle,
    WarmGrace {
        last_hidden_ms: u32,
    },
    Pending {
        target: u32,
        started_ms: u32,
        delay_ms: u32,
    },
    Visible {
        target: u32,
    },
}

/// Single-slot tooltip controller supporting encoder focus and pointer hover.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct TooltipSlot {
    config: TooltipConfig,
    state: TooltipState,
}

impl Default for TooltipSlot {
    fn default() -> Self {
        Self::with_defaults()
    }
}

impl TooltipSlot {
    /// Creates a new slot with explicit timing configuration.
    #[inline]
    pub const fn new(config: TooltipConfig) -> Self {
        Self {
            config,
            state: TooltipState::Idle,
        }
    }

    /// Creates a new slot with default embedded timing (`500 / 100 / 300 ms`).
    #[inline]
    pub const fn with_defaults() -> Self {
        Self::new(TooltipConfig {
            initial_delay_ms: 500,
            warm_delay_ms: 100,
            grace_period_ms: 300,
        })
    }

    /// Returns the currently visible target ID, if any.
    #[inline]
    pub const fn visible(&self) -> Option<u32> {
        match self.state {
            TooltipState::Visible { target } => Some(target),
            _ => None,
        }
    }

    /// Immediately clears any pending, visible, or grace-period state.
    pub fn dismiss(&mut self) -> TooltipUpdate {
        let was_visible = self.visible().is_some();
        self.state = TooltipState::Idle;
        TooltipUpdate {
            visible: None,
            changed: was_visible,
            next_deadline_ms: None,
        }
    }

    /// Advances the tooltip state machine.
    ///
    /// - `target`: currently focused (encoder) or hovered widget ID.
    /// - `menu_open`: when `true`, immediately releases the tooltip layer so it
    ///   never obscures menus or steals the back key.
    /// - `now_ms`: monotonic millisecond clock (wrapping `u32` safe).
    pub fn update(&mut self, target: Option<u32>, menu_open: bool, now_ms: u32) -> TooltipUpdate {
        if menu_open {
            return self.dismiss();
        }

        let prev_visible = self.visible();

        let (next_state, next_deadline_ms) = match (self.state, target) {
            // Focus/hover removed.
            (TooltipState::Visible { .. }, None) => {
                if self.config.grace_period_ms == 0 {
                    (TooltipState::Idle, None)
                } else {
                    (
                        TooltipState::WarmGrace {
                            last_hidden_ms: now_ms,
                        },
                        Some(now_ms.wrapping_add(self.config.grace_period_ms)),
                    )
                }
            }
            (TooltipState::WarmGrace { last_hidden_ms }, None) => {
                if now_ms.wrapping_sub(last_hidden_ms) >= self.config.grace_period_ms {
                    (TooltipState::Idle, None)
                } else {
                    (
                        TooltipState::WarmGrace { last_hidden_ms },
                        Some(last_hidden_ms.wrapping_add(self.config.grace_period_ms)),
                    )
                }
            }
            (TooltipState::Pending { .. }, None) | (TooltipState::Idle, None) => {
                (TooltipState::Idle, None)
            }

            // Target is active.
            (TooltipState::Visible { target: cur }, Some(id)) => {
                if cur == id || self.config.warm_delay_ms == 0 {
                    (TooltipState::Visible { target: id }, None)
                } else {
                    let delay_ms = self.config.warm_delay_ms;
                    (
                        TooltipState::Pending {
                            target: id,
                            started_ms: now_ms,
                            delay_ms,
                        },
                        Some(now_ms.wrapping_add(delay_ms)),
                    )
                }
            }
            (
                TooltipState::Pending {
                    target: cur,
                    started_ms,
                    delay_ms,
                },
                Some(id),
            ) => {
                if cur == id {
                    if now_ms.wrapping_sub(started_ms) >= delay_ms {
                        (TooltipState::Visible { target: id }, None)
                    } else {
                        (
                            TooltipState::Pending {
                                target: id,
                                started_ms,
                                delay_ms,
                            },
                            Some(started_ms.wrapping_add(delay_ms)),
                        )
                    }
                } else {
                    (
                        TooltipState::Pending {
                            target: id,
                            started_ms: now_ms,
                            delay_ms,
                        },
                        Some(now_ms.wrapping_add(delay_ms)),
                    )
                }
            }
            (TooltipState::WarmGrace { last_hidden_ms }, Some(id)) => {
                let delay_ms = if now_ms.wrapping_sub(last_hidden_ms) < self.config.grace_period_ms
                {
                    self.config.warm_delay_ms
                } else {
                    self.config.initial_delay_ms
                };
                if delay_ms == 0 {
                    (TooltipState::Visible { target: id }, None)
                } else {
                    (
                        TooltipState::Pending {
                            target: id,
                            started_ms: now_ms,
                            delay_ms,
                        },
                        Some(now_ms.wrapping_add(delay_ms)),
                    )
                }
            }
            (TooltipState::Idle, Some(id)) => {
                let delay_ms = self.config.initial_delay_ms;
                if delay_ms == 0 {
                    (TooltipState::Visible { target: id }, None)
                } else {
                    (
                        TooltipState::Pending {
                            target: id,
                            started_ms: now_ms,
                            delay_ms,
                        },
                        Some(now_ms.wrapping_add(delay_ms)),
                    )
                }
            }
        };

        self.state = next_state;
        let visible = self.visible();
        TooltipUpdate {
            visible,
            changed: visible != prev_visible,
            next_deadline_ms,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_pass_does_not_show_tooltip() {
        let mut slot = TooltipSlot::with_defaults();
        let u1 = slot.update(Some(1), false, 0);
        assert_eq!(u1.visible, None);
        assert!(!u1.changed);
        assert_eq!(u1.next_deadline_ms, Some(500));

        // Leave before initial delay expires.
        let u2 = slot.update(None, false, 499);
        assert_eq!(u2.visible, None);
        assert!(!u2.changed);
        assert_eq!(u2.next_deadline_ms, None);
    }

    #[test]
    fn initial_delay_and_warm_switch_across_targets() {
        let mut slot = TooltipSlot::with_defaults();
        assert_eq!(slot.update(Some(1), false, 100).visible, None);
        let shown = slot.update(Some(1), false, 600);
        assert_eq!(shown.visible, Some(1));
        assert!(shown.changed);
        assert_eq!(shown.next_deadline_ms, None);

        // Staying on same target does not trigger redraw.
        let steady = slot.update(Some(1), false, 700);
        assert_eq!(steady.visible, Some(1));
        assert!(!steady.changed);
        assert_eq!(steady.next_deadline_ms, None);

        // Switching to target 2 uses warm delay (100 ms).
        let switched = slot.update(Some(2), false, 800);
        assert_eq!(switched.visible, None);
        assert!(switched.changed);
        assert_eq!(switched.next_deadline_ms, Some(900));

        let shown2 = slot.update(Some(2), false, 900);
        assert_eq!(shown2.visible, Some(2));
        assert!(shown2.changed);
        assert_eq!(shown2.next_deadline_ms, None);
    }

    #[test]
    fn grace_period_keeps_warm_switch_then_expires_to_cold() {
        let mut slot = TooltipSlot::with_defaults();
        slot.update(Some(1), false, 0);
        assert_eq!(slot.update(Some(1), false, 500).visible, Some(1));

        // Focus removed -> enters 300 ms grace period.
        let hidden = slot.update(None, false, 600);
        assert_eq!(hidden.visible, None);
        assert!(hidden.changed);
        assert_eq!(hidden.next_deadline_ms, Some(900));

        // Re-focus inside grace period uses warm delay (100 ms).
        let warm = slot.update(Some(2), false, 850);
        assert_eq!(warm.visible, None);
        assert_eq!(warm.next_deadline_ms, Some(950));
        assert_eq!(slot.update(Some(2), false, 950).visible, Some(2));

        // Remove and wait past grace period -> reverts to cold initial delay (500 ms).
        slot.update(None, false, 1000);
        let expired = slot.update(None, false, 1300);
        assert_eq!(expired.next_deadline_ms, None);
        let cold = slot.update(Some(3), false, 1400);
        assert_eq!(cold.next_deadline_ms, Some(1900));
    }

    #[test]
    fn menu_open_releases_tooltip_immediately() {
        let mut slot = TooltipSlot::with_defaults();
        slot.update(Some(1), false, 0);
        assert_eq!(slot.update(Some(1), false, 500).visible, Some(1));

        let closed = slot.update(Some(1), true, 550);
        assert_eq!(closed.visible, None);
        assert!(closed.changed);
        assert_eq!(closed.next_deadline_ms, None);

        // Subsequent updates while menu is open produce no changes or deadlines.
        let still_open = slot.update(Some(2), true, 1000);
        assert_eq!(still_open.visible, None);
        assert!(!still_open.changed);
        assert_eq!(still_open.next_deadline_ms, None);
    }

    #[test]
    fn monotonic_timer_wraparound_is_safe() {
        let mut slot = TooltipSlot::with_defaults();
        let start = u32::MAX - 200;
        let u1 = slot.update(Some(7), false, start);
        assert_eq!(u1.visible, None);
        assert_eq!(u1.next_deadline_ms, Some(start.wrapping_add(500)));

        // Still before 500 ms elapsed across wraparound.
        assert_eq!(slot.update(Some(7), false, start.wrapping_add(499)).visible, None);
        // Exactly at 500 ms elapsed across wraparound.
        let shown = slot.update(Some(7), false, start.wrapping_add(500));
        assert_eq!(shown.visible, Some(7));
        assert!(shown.changed);
    }
}
