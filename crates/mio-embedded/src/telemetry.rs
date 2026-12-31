//! Shared display state and timestamp-driven transitions for telemetry readouts.
//!
//! Distinguishes a real zero reading from unsampled, stale, offline, and invalid
//! values using text labels and symbolic markers that remain legible on
//! monochrome displays without relying on color.

use crate::{DamageList, IRect};

/// Coarse display status for a telemetry value, independent of the payload type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum TelemetryStatus {
    /// No sample has been received yet.
    #[default]
    Unsampled,
    /// A valid sample was received within the freshness window.
    Fresh,
    /// The last valid sample exceeded the configured timeout.
    Stale,
    /// The telemetry source is disconnected or offline.
    Offline,
    /// The latest sample failed validation (e.g. NaN or out of range).
    Invalid,
}

impl TelemetryStatus {
    /// Short ASCII label suitable for monochrome status badges.
    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Unsampled => "--",
            Self::Fresh => "OK",
            Self::Stale => "STALE",
            Self::Offline => "OFFLINE",
            Self::Invalid => "INVALID",
        }
    }

    /// Single-character prefix/marker for compact monochrome readouts.
    #[inline]
    pub const fn marker(self) -> &'static str {
        match self {
            Self::Unsampled => "-",
            Self::Fresh => "",
            Self::Stale => "~",
            Self::Offline => "!",
            Self::Invalid => "X",
        }
    }

    /// Returns `true` when the reading is current and usable without warning.
    #[inline]
    pub const fn is_fresh(self) -> bool {
        matches!(self, Self::Fresh)
    }

    /// Returns `true` when the slot carries a warning or missing state.
    #[inline]
    pub const fn needs_attention(self) -> bool {
        !matches!(self, Self::Fresh)
    }
}

/// Telemetry value together with its display state and sample timestamp.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TelemetryState<T> {
    /// No sample has been recorded yet.
    #[default]
    Unsampled,
    /// Valid sample within the freshness window.
    Fresh { value: T, sampled_at_ms: u64 },
    /// Last valid sample has exceeded `stale_after_ms`.
    Stale { value: T, sampled_at_ms: u64 },
    /// Source is currently offline/disconnected.
    Offline,
    /// Latest reading was rejected as invalid.
    Invalid,
}

impl<T: Copy> TelemetryState<T> {
    /// Returns the coarse status classification for this state.
    #[inline]
    pub const fn status(&self) -> TelemetryStatus {
        match self {
            Self::Unsampled => TelemetryStatus::Unsampled,
            Self::Fresh { .. } => TelemetryStatus::Fresh,
            Self::Stale { .. } => TelemetryStatus::Stale,
            Self::Offline => TelemetryStatus::Offline,
            Self::Invalid => TelemetryStatus::Invalid,
        }
    }

    /// Short monochrome-safe label for this state.
    #[inline]
    pub const fn label(&self) -> &'static str {
        self.status().label()
    }

    /// Compact monochrome-safe marker character for this state.
    #[inline]
    pub const fn marker(&self) -> &'static str {
        self.status().marker()
    }

    /// Returns the value only if it is [`Self::Fresh`].
    #[inline]
    pub const fn fresh_value(&self) -> Option<T> {
        match self {
            Self::Fresh { value, .. } => Some(*value),
            _ => None,
        }
    }

    /// Returns the last numeric reading if the state is [`Self::Fresh`] or [`Self::Stale`].
    #[inline]
    pub const fn last_value(&self) -> Option<T> {
        match self {
            Self::Fresh { value, .. } | Self::Stale { value, .. } => Some(*value),
            _ => None,
        }
    }

    /// Evaluates timeout transitions at `now_ms`.
    #[inline]
    pub fn evaluate_timeout(self, now_ms: u64, stale_after_ms: u64) -> Self {
        match self {
            Self::Fresh {
                value,
                sampled_at_ms,
            } if now_ms.saturating_sub(sampled_at_ms) > stale_after_ms => Self::Stale {
                value,
                sampled_at_ms,
            },
            other => other,
        }
    }
}

/// A screen-bound telemetry readout that tracks its own dirty invalidation.
///
/// Only emits its `bounds` into a [`DamageList`] when its visible
/// [`TelemetryState`] changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TelemetrySlot<T> {
    bounds: IRect,
    stale_after_ms: u64,
    state: TelemetryState<T>,
    rendered: TelemetryState<T>,
}

impl<T: Copy + PartialEq> TelemetrySlot<T> {
    /// Creates a new unsampled slot covering `bounds` with timeout `stale_after_ms`.
    #[inline]
    pub const fn new(bounds: IRect, stale_after_ms: u64) -> Self {
        Self {
            bounds,
            stale_after_ms,
            state: TelemetryState::Unsampled,
            rendered: TelemetryState::Unsampled,
        }
    }

    /// Bounds of this readout on screen.
    #[inline]
    pub const fn bounds(&self) -> IRect {
        self.bounds
    }

    /// Current telemetry state.
    #[inline]
    pub const fn state(&self) -> TelemetryState<T> {
        self.state
    }

    /// Records a valid sample at `sampled_at_ms` (including a real zero value).
    #[inline]
    pub fn record(&mut self, value: T, sampled_at_ms: u64) {
        self.state = TelemetryState::Fresh {
            value,
            sampled_at_ms,
        };
    }

    /// Marks the source as offline/disconnected.
    #[inline]
    pub fn mark_offline(&mut self) {
        self.state = TelemetryState::Offline;
    }

    /// Marks the latest sample as invalid.
    #[inline]
    pub fn mark_invalid(&mut self) {
        self.state = TelemetryState::Invalid;
    }

    /// Advances the timeout check to `now_ms`.
    #[inline]
    pub fn tick(&mut self, now_ms: u64) -> TelemetryState<T> {
        self.state = self.state.evaluate_timeout(now_ms, self.stale_after_ms);
        self.state
    }

    /// Returns `Some(bounds)` if the state changed since the last render,
    /// and marks the current state as rendered.
    #[inline]
    pub fn take_damage(&mut self) -> Option<IRect> {
        if self.state != self.rendered && !self.bounds.is_empty() {
            self.rendered = self.state;
            Some(self.bounds)
        } else {
            None
        }
    }

    /// Pushes this slot's bounds into `damage` if it needs redraw.
    #[inline]
    pub fn record_damage<const N: usize>(&mut self, damage: &mut DamageList<N>) -> bool {
        if let Some(rect) = self.take_damage() {
            damage.push(rect);
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_zero_from_unsampled_stale_offline_invalid() {
        let unsampled: TelemetryState<i32> = TelemetryState::Unsampled;
        let zero = TelemetryState::Fresh {
            value: 0,
            sampled_at_ms: 100,
        };
        let stale = zero.evaluate_timeout(1_200, 1_000);
        let offline: TelemetryState<i32> = TelemetryState::Offline;
        let invalid: TelemetryState<i32> = TelemetryState::Invalid;

        assert_eq!(unsampled.fresh_value(), None);
        assert_eq!(unsampled.last_value(), None);
        assert_eq!(unsampled.label(), "--");
        assert_eq!(unsampled.marker(), "-");

        assert_eq!(zero.fresh_value(), Some(0));
        assert_eq!(zero.last_value(), Some(0));
        assert_eq!(zero.label(), "OK");
        assert_eq!(zero.marker(), "");

        assert_eq!(stale.fresh_value(), None);
        assert_eq!(stale.last_value(), Some(0));
        assert_eq!(stale.label(), "STALE");
        assert_eq!(stale.marker(), "~");

        assert_eq!(offline.fresh_value(), None);
        assert_eq!(offline.last_value(), None);
        assert_eq!(offline.label(), "OFFLINE");
        assert_eq!(offline.marker(), "!");

        assert_eq!(invalid.fresh_value(), None);
        assert_eq!(invalid.last_value(), None);
        assert_eq!(invalid.label(), "INVALID");
        assert_eq!(invalid.marker(), "X");
    }

    #[test]
    fn replay_normal_timeout_offline_invalid_recovery_and_damage() {
        let temp_rect = IRect::new(0, 0, 64, 16);
        let rpm_rect = IRect::new(64, 0, 64, 16);
        let mut temp: TelemetrySlot<i32> = TelemetrySlot::new(temp_rect, 1_000);
        let mut rpm: TelemetrySlot<i32> = TelemetrySlot::new(rpm_rect, 1_000);
        let mut damage: DamageList<4> = DamageList::new();

        // Initial unsampled state has no diff.
        assert!(!temp.record_damage(&mut damage));
        assert!(!rpm.record_damage(&mut damage));
        assert!(damage.is_empty());

        // Normal sample on temp only: only temp region is damaged.
        temp.record(23, 100);
        assert!(temp.record_damage(&mut damage));
        assert!(!rpm.record_damage(&mut damage));
        assert_eq!(damage.len(), 1);
        assert_eq!(damage.as_slice()[0], temp_rect);
        damage.clear();

        // Within timeout window: no state change, no damage.
        assert_eq!(temp.tick(1_100).status(), TelemetryStatus::Fresh);
        assert!(!temp.record_damage(&mut damage));
        assert!(damage.is_empty());

        // Exceeds timeout window: transitions to Stale, only temp region damaged.
        assert_eq!(temp.tick(1_101).status(), TelemetryStatus::Stale);
        assert_eq!(temp.state().last_value(), Some(23));
        assert!(temp.record_damage(&mut damage));
        assert_eq!(damage.len(), 1);
        assert_eq!(damage.as_slice()[0], temp_rect);
        damage.clear();

        // Disconnect.
        temp.mark_offline();
        assert_eq!(temp.state().status(), TelemetryStatus::Offline);
        assert!(temp.record_damage(&mut damage));
        assert_eq!(damage.as_slice()[0], temp_rect);
        damage.clear();

        // Invalid reading.
        temp.mark_invalid();
        assert_eq!(temp.state().status(), TelemetryStatus::Invalid);
        assert!(temp.record_damage(&mut damage));
        assert_eq!(damage.as_slice()[0], temp_rect);
        damage.clear();

        // Recovery with a real zero value.
        temp.record(0, 2_000);
        assert_eq!(temp.state().status(), TelemetryStatus::Fresh);
        assert_eq!(temp.state().fresh_value(), Some(0));
        assert!(temp.record_damage(&mut damage));
        assert_eq!(damage.as_slice()[0], temp_rect);
    }

    #[test]
    fn clock_underflow_is_safe() {
        let state = TelemetryState::Fresh {
            value: 42,
            sampled_at_ms: 500,
        };
        assert_eq!(
            state.evaluate_timeout(100, 200).status(),
            TelemetryStatus::Fresh
        );
    }
}
