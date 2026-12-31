//! Dual-thumb range slider state and constraint solver (`#![no_std]`, zero-heap).
//!
//! Designed for alarm lower/upper bound selection with deterministic
//! overlapping-thumb selection, keyboard switching, non-crossing drag
//! constraints, zero-span safety, and non-divisible step snapping.

/// Which thumb of a dual-thumb range slider is currently selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum RangeThumb {
    #[default]
    Low,
    High,
}

impl RangeThumb {
    /// Returns the opposite thumb.
    #[inline]
    pub const fn other(self) -> Self {
        match self {
            Self::Low => Self::High,
            Self::High => Self::Low,
        }
    }
}

/// Immutable configuration for a dual-thumb range slider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct RangeSliderConfig {
    /// Inclusive lower bound of the slider range.
    pub min: i32,
    /// Inclusive upper bound of the slider range (clamped `>= min`).
    pub max: i32,
    /// Step size for keyboard fine-tuning and snapping (clamped `>= 1`).
    pub step: i32,
    /// Minimum allowed gap `high - low` (clamped to `[0, max - min]`).
    pub min_gap: i32,
}

impl RangeSliderConfig {
    /// Creates a normalized configuration.
    #[inline]
    pub const fn new(min: i32, max: i32, step: i32, min_gap: i32) -> Self {
        let max = if max < min { min } else { max };
        let step = if step < 1 { 1 } else { step };
        let span = (max as i64) - (min as i64);
        let gap = if min_gap < 0 {
            0
        } else if (min_gap as i64) > span {
            span as i32
        } else {
            min_gap
        };
        Self {
            min,
            max,
            step,
            min_gap: gap,
        }
    }

    /// Total span `max - min` as `i64` to avoid overflow.
    #[inline]
    pub const fn span(self) -> i64 {
        (self.max as i64) - (self.min as i64)
    }

    /// Returns the effective minimum gap clamped to `[0, span]`.
    #[inline]
    pub const fn effective_min_gap(self) -> i64 {
        let span = self.span();
        if self.min_gap < 0 {
            0
        } else if (self.min_gap as i64) > span {
            span
        } else {
            self.min_gap as i64
        }
    }

    /// Snaps `value` to the nearest step relative to `min`, clamped to `[min, max]`.
    ///
    /// For non-divisible step sizes (e.g. `min=0, max=10, step=3`), `max` itself
    /// is always reachable if `value` is closer to `max` than to the last full step.
    pub const fn snap(self, value: i32) -> i32 {
        let min = self.min as i64;
        let max = self.max as i64;
        let v = if (value as i64) < min {
            min
        } else if (value as i64) > max {
            max
        } else {
            value as i64
        };
        let step = if self.step < 1 { 1 } else { self.step as i64 };
        if min == max || step <= 1 {
            return v as i32;
        }
        let offset = v - min;
        let rem = offset % step;
        let stepped = if rem * 2 >= step {
            offset + (step - rem)
        } else {
            offset - rem
        };
        let snapped = min + stepped;
        // If the snapped value overshoots max, clamp to max (handles non-divisible steps).
        let candidate = if snapped > max { max } else { snapped };
        // Also snap to max if v is strictly closer to max than to candidate.
        let dist_cand = if v >= candidate {
            v - candidate
        } else {
            candidate - v
        };
        let dist_max = max - v;
        if dist_max < dist_cand {
            max as i32
        } else {
            candidate as i32
        }
    }
}

/// Interactive state for a dual-thumb range slider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct RangeSliderState {
    low: i32,
    high: i32,
    active: RangeThumb,
    dragging: bool,
}

impl RangeSliderState {
    /// Creates a new state, normalizing `low` and `high` to satisfy range and `min_gap`.
    #[inline]
    pub const fn new(config: RangeSliderConfig, low: i32, high: i32) -> Self {
        let mut s = Self {
            low,
            high,
            active: RangeThumb::Low,
            dragging: false,
        };
        s.normalize(config);
        s
    }

    /// Current committed `(low, high)` values.
    #[inline]
    pub const fn values(&self) -> (i32, i32) {
        (self.low, self.high)
    }

    /// Current lower thumb value.
    #[inline]
    pub const fn low(&self) -> i32 {
        self.low
    }

    /// Current upper thumb value.
    #[inline]
    pub const fn high(&self) -> i32 {
        self.high
    }

    /// Currently active (keyboard-focused or dragged) thumb.
    #[inline]
    pub const fn active(&self) -> RangeThumb {
        self.active
    }

    /// Whether a pointer drag is currently in progress.
    #[inline]
    pub const fn is_dragging(&self) -> bool {
        self.dragging
    }

    /// Enforces `min <= low <= high <= max` and `high - low >= effective_min_gap`.
    pub const fn normalize(&mut self, config: RangeSliderConfig) {
        let min = config.min as i64;
        let max = config.max as i64;
        let gap = config.effective_min_gap();

        let mut low = if (self.low as i64) < min {
            min
        } else if (self.low as i64) > max {
            max
        } else {
            self.low as i64
        };
        let mut high = if (self.high as i64) < min {
            min
        } else if (self.high as i64) > max {
            max
        } else {
            self.high as i64
        };

        if high < low {
            (low, high) = (high, low);
        }

        if high - low < gap {
            let needed = gap - (high - low);
            let room_right = max - high;
            if room_right >= needed {
                high += needed;
            } else {
                high = max;
                low = if high - gap > min { high - gap } else { min };
            }
        }

        self.low = low as i32;
        self.high = high as i32;
    }

    /// Switches the active thumb for keyboard navigation.
    #[inline]
    pub fn toggle_active(&mut self) -> RangeThumb {
        self.active = self.active.other();
        self.active
    }

    /// Explicitly selects the active thumb.
    #[inline]
    pub fn set_active(&mut self, thumb: RangeThumb) {
        self.active = thumb;
    }

    /// Selects which thumb should respond to a pointer press at `target`.
    ///
    /// Rules when thumbs overlap (`low == high`) or are equidistant from `target`:
    /// - If `target < low`, selects [`RangeThumb::Low`].
    /// - If `target > high`, selects [`RangeThumb::High`].
    /// - If `target == low == high`, selects `High` when pinned at `min`,
    ///   `Low` when pinned at `max`, otherwise keeps the current `active` thumb.
    pub fn select_thumb_at(&mut self, config: RangeSliderConfig, target: i32) -> RangeThumb {
        let t = target as i64;
        let low = self.low as i64;
        let high = self.high as i64;

        let d_low = (t - low).abs();
        let d_high = (t - high).abs();

        let thumb = if d_low < d_high {
            RangeThumb::Low
        } else if d_high < d_low {
            RangeThumb::High
        } else if low == high {
            if t < low {
                RangeThumb::Low
            } else if t > high || (self.low == config.min && self.high < config.max) {
                RangeThumb::High
            } else if self.high == config.max && self.low > config.min {
                RangeThumb::Low
            } else {
                self.active
            }
        } else if t <= low {
            RangeThumb::Low
        } else if t >= high {
            RangeThumb::High
        } else {
            self.active
        };

        self.active = thumb;
        thumb
    }

    /// Handles a pointer-down at `target`, selecting a thumb and applying the position.
    /// Returns `true` if either thumb value changed.
    pub fn pointer_down(&mut self, config: RangeSliderConfig, target: i32) -> bool {
        self.dragging = true;
        self.select_thumb_at(config, target);
        self.apply_active_value(config, target)
    }

    /// Handles a pointer-drag to `target` without allowing thumbs to cross.
    /// Returns `true` if the active thumb value changed.
    pub fn pointer_drag(&mut self, config: RangeSliderConfig, target: i32) -> bool {
        if !self.dragging {
            return false;
        }
        self.apply_active_value(config, target)
    }

    /// Ends an active pointer drag.
    #[inline]
    pub fn pointer_up(&mut self) {
        self.dragging = false;
    }

    /// Nudges the currently active thumb by `steps * config.step` (keyboard fine-tuning).
    /// Returns `true` if the value changed.
    pub fn nudge(&mut self, config: RangeSliderConfig, steps: i32) -> bool {
        if steps == 0 || config.span() == 0 {
            return false;
        }
        let step = if config.step < 1 { 1 } else { config.step as i64 };
        let current = match self.active {
            RangeThumb::Low => self.low as i64,
            RangeThumb::High => self.high as i64,
        };
        let target = current.saturating_add((steps as i64).saturating_mul(step));
        let clamped = target.clamp(config.min as i64, config.max as i64) as i32;
        self.apply_active_value(config, clamped)
    }

    fn apply_active_value(&mut self, config: RangeSliderConfig, target: i32) -> bool {
        let gap = config.effective_min_gap();
        let snapped = config.snap(target) as i64;
        let min = config.min as i64;
        let max = config.max as i64;

        match self.active {
            RangeThumb::Low => {
                let upper = (self.high as i64 - gap).max(min);
                let next = snapped.clamp(min, upper) as i32;
                if next != self.low {
                    self.low = next;
                    true
                } else {
                    false
                }
            }
            RangeThumb::High => {
                let lower = (self.low as i64 + gap).min(max);
                let next = snapped.clamp(lower, max) as i32;
                if next != self.high {
                    self.high = next;
                    true
                } else {
                    false
                }
            }
        }
    }
}

/// Maps a value in `[min, max]` to a track pixel offset in `[0, track_w]`.
/// Returns `0` when `min == max` (zero span) or `track_w <= 0`.
#[inline]
pub const fn value_to_px(value: i32, min: i32, max: i32, track_w: i32) -> i32 {
    if track_w <= 0 || max <= min {
        return 0;
    }
    let span = (max as i64) - (min as i64);
    let rel = (value as i64) - (min as i64);
    let clamped = if rel < 0 {
        0
    } else if rel > span {
        span
    } else {
        rel
    };
    ((clamped * (track_w as i64)) / span) as i32
}

/// Maps a track pixel offset in `[0, track_w]` to a value in `[min, max]`.
/// Returns `min` when `min == max` (zero span) or `track_w <= 0`.
#[inline]
pub const fn px_to_value(rel_x: i32, min: i32, max: i32, track_w: i32) -> i32 {
    if track_w <= 0 || max <= min {
        return min;
    }
    let span = (max as i64) - (min as i64);
    let w = track_w as i64;
    let x = if rel_x < 0 {
        0
    } else if rel_x > track_w {
        w
    } else {
        rel_x as i64
    };
    ((min as i64) + (x * span + w / 2) / w) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_span_stays_pinned_and_safe() {
        let cfg = RangeSliderConfig::new(50, 50, 5, 10);
        assert_eq!(cfg.effective_min_gap(), 0);
        let mut s = RangeSliderState::new(cfg, 10, 90);
        assert_eq!(s.values(), (50, 50));
        assert!(!s.pointer_down(cfg, 100));
        assert!(!s.pointer_drag(cfg, 0));
        assert!(!s.nudge(cfg, 1));
        assert_eq!(s.values(), (50, 50));
        assert_eq!(value_to_px(50, 50, 50, 100), 0);
        assert_eq!(px_to_value(50, 50, 50, 100), 50);
    }

    #[test]
    fn reverse_drag_never_crosses() {
        let cfg = RangeSliderConfig::new(0, 100, 1, 10);
        let mut s = RangeSliderState::new(cfg, 30, 70);

        // Drag Low right past High: clamped to high - min_gap = 60.
        s.pointer_down(cfg, 30);
        assert_eq!(s.active(), RangeThumb::Low);
        s.pointer_drag(cfg, 95);
        assert_eq!(s.values(), (60, 70));
        s.pointer_up();

        // Drag High left past Low: clamped to low + min_gap = 70.
        s.pointer_down(cfg, 70);
        assert_eq!(s.active(), RangeThumb::High);
        s.pointer_drag(cfg, 10);
        assert_eq!(s.values(), (60, 70));
        s.pointer_up();
    }

    #[test]
    fn overlapping_thumb_selection_rules() {
        let cfg = RangeSliderConfig::new(0, 100, 1, 0);
        let mut s = RangeSliderState::new(cfg, 50, 50);

        // Clicking strictly below selects Low.
        assert_eq!(s.select_thumb_at(cfg, 40), RangeThumb::Low);
        // Clicking strictly above selects High.
        assert_eq!(s.select_thumb_at(cfg, 60), RangeThumb::High);
        // Clicking exact overlap in middle keeps current active (High).
        assert_eq!(s.select_thumb_at(cfg, 50), RangeThumb::High);

        // Pinned at min: exact overlap selects High so user can pull it right.
        let mut at_min = RangeSliderState::new(cfg, 0, 0);
        assert_eq!(at_min.select_thumb_at(cfg, 0), RangeThumb::High);

        // Pinned at max: exact overlap selects Low so user can pull it left.
        let mut at_max = RangeSliderState::new(cfg, 100, 100);
        assert_eq!(at_max.select_thumb_at(cfg, 100), RangeThumb::Low);
    }

    #[test]
    fn keyboard_switch_and_fine_tuning() {
        let cfg = RangeSliderConfig::new(0, 100, 5, 10);
        let mut s = RangeSliderState::new(cfg, 40, 55);
        assert_eq!(s.active(), RangeThumb::Low);

        // Nudge Low right by 1 step -> 45 (gap becomes 10).
        assert!(s.nudge(cfg, 1));
        assert_eq!(s.values(), (45, 55));

        // Nudge Low right again -> blocked by min_gap = 10.
        assert!(!s.nudge(cfg, 1));
        assert_eq!(s.values(), (45, 55));

        // Switch to High and nudge right -> 60.
        assert_eq!(s.toggle_active(), RangeThumb::High);
        assert!(s.nudge(cfg, 1));
        assert_eq!(s.values(), (45, 60));

        // Nudge High left by 3 steps -> clamped to 45 + 10 = 55.
        assert!(s.nudge(cfg, -3));
        assert_eq!(s.values(), (45, 55));
    }

    #[test]
    fn non_divisible_step_sizes_stay_in_bounds() {
        // Range 0..=10 with step 3: valid snaps include 0, 3, 6, 9, 10.
        let cfg = RangeSliderConfig::new(0, 10, 3, 2);
        assert_eq!(cfg.snap(0), 0);
        assert_eq!(cfg.snap(8), 9);
        assert_eq!(cfg.snap(10), 10);

        let mut s = RangeSliderState::new(cfg, 3, 9);
        s.set_active(RangeThumb::High);
        assert!(s.nudge(cfg, 1));
        assert_eq!(s.values(), (3, 10));
        assert!(!s.nudge(cfg, 1));
    }

    #[test]
    fn normalize_enforces_gap_near_upper_bound() {
        let cfg = RangeSliderConfig::new(0, 20, 1, 8);
        let s = RangeSliderState::new(cfg, 18, 19);
        assert_eq!(s.values(), (12, 20));
        assert!(s.high() - s.low() >= 8);
    }
}
