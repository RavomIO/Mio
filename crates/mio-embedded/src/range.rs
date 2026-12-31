//! Shared fixed-point range model for sliders, numeric inputs, and progress bars.

use crate::motion::Q16_ONE;

/// Shared range state holding bounds, step size, and current value.
///
/// Multiple widgets (e.g. slider, numeric box, read-only progress bar) read
/// from the same `RangeModel` so they remain consistent within a frame.
/// Provides two write paths:
/// - [`RangeModel::sync`]: silent update from the model/external state (no notification).
/// - [`RangeModel::commit`]: user-initiated change that notifies only when the normalized value changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct RangeModel {
    min: i32,
    max: i32,
    step: i32,
    value: i32,
    revision: u32,
    changed: bool,
}

impl RangeModel {
    /// Creates a new range model, normalizing `min <= max`, `step >= 0`,
    /// and clamping/snapping `value` into `[min, max]`.
    #[inline]
    pub const fn new(min: i32, max: i32, step: i32, value: i32) -> Self {
        let max = if max < min { min } else { max };
        let step = if step < 0 { 0 } else { step };
        let value = normalize_value(min, max, step, value);
        Self {
            min,
            max,
            step,
            value,
            revision: 0,
            changed: false,
        }
    }

    /// Lower bound (inclusive).
    #[inline]
    pub const fn min(&self) -> i32 {
        self.min
    }

    /// Upper bound (inclusive).
    #[inline]
    pub const fn max(&self) -> i32 {
        self.max
    }

    /// Step increment (`0` means continuous / no step snapping).
    #[inline]
    pub const fn step(&self) -> i32 {
        self.step
    }

    /// Current normalized value within `[min, max]`.
    #[inline]
    pub const fn value(&self) -> i32 {
        self.value
    }

    /// Monotonic counter incremented when a change notification is emitted.
    #[inline]
    pub const fn revision(&self) -> u32 {
        self.revision
    }

    /// Returns `true` if an unconsumed change notification is pending.
    #[inline]
    pub const fn is_changed(&self) -> bool {
        self.changed
    }

    /// Consumes and returns the pending change notification flag.
    #[inline]
    pub fn take_changed(&mut self) -> bool {
        let was_changed = self.changed;
        self.changed = false;
        was_changed
    }

    /// Normalized position in Q16 fixed-point format `[0, Q16_ONE]`.
    /// Returns `0` when `min == max`.
    #[inline]
    pub const fn ratio_q16(&self) -> i32 {
        let span = (self.max as i64) - (self.min as i64);
        if span <= 0 {
            return 0;
        }
        let offset = (self.value as i64) - (self.min as i64);
        ((offset * (Q16_ONE as i64)) / span) as i32
    }

    /// Silent sync: updates the value after clamping/snapping without emitting
    /// a change notification or bumping [`revision`](Self::revision).
    /// Returns `true` if the stored value changed.
    #[inline]
    pub fn sync(&mut self, value: i32) -> bool {
        let next = normalize_value(self.min, self.max, self.step, value);
        if next == self.value {
            return false;
        }
        self.value = next;
        true
    }

    /// User commit: normalizes `value` and emits a single notification only
    /// if the normalized value differs from the current value.
    /// Returns `true` if a notification was emitted.
    #[inline]
    pub fn commit(&mut self, value: i32) -> bool {
        let next = normalize_value(self.min, self.max, self.step, value);
        if next == self.value {
            return false;
        }
        self.value = next;
        self.revision = self.revision.wrapping_add(1);
        self.changed = true;
        true
    }

    /// Updates `[min, max]` and clamps/snaps the current value once.
    /// Emits a single notification only if the value actually changed.
    #[inline]
    pub fn set_bounds(&mut self, min: i32, max: i32) -> bool {
        let max = if max < min { min } else { max };
        self.min = min;
        self.max = max;
        let next = normalize_value(self.min, self.max, self.step, self.value);
        if next == self.value {
            return false;
        }
        self.value = next;
        self.revision = self.revision.wrapping_add(1);
        self.changed = true;
        true
    }

    /// Updates `step` (negative values become `0`) and re-normalizes the
    /// current value once. Emits a notification only if the value changed.
    #[inline]
    pub fn set_step(&mut self, step: i32) -> bool {
        self.step = if step < 0 { 0 } else { step };
        let next = normalize_value(self.min, self.max, self.step, self.value);
        if next == self.value {
            return false;
        }
        self.value = next;
        self.revision = self.revision.wrapping_add(1);
        self.changed = true;
        true
    }
}

/// Clamps `value` to `[min, max]` and snaps to `step` relative to `min`.
///
/// The upper endpoint `max` is always reachable even when `(max - min)` is not
/// evenly divisible by `step`.
#[inline]
const fn normalize_value(min: i32, max: i32, step: i32, value: i32) -> i32 {
    if value <= min {
        return min;
    }
    if value >= max {
        return max;
    }
    if step <= 0 {
        return value;
    }

    let offset = (value as i64) - (min as i64);
    let s = step as i64;
    let snapped_offset = ((offset + s / 2) / s) * s;
    let snapped = (min as i64) + snapped_offset;
    if snapped >= (max as i64) {
        max
    } else {
        snapped as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_state_stays_consistent_across_reads() {
        let mut model = RangeModel::new(0, 100, 5, 20);
        assert!(model.commit(65));
        // Slider, numeric box, and progress bar read the same state in one frame.
        let slider_val = model.value();
        let numeric_val = model.value();
        let bar_ratio = model.ratio_q16();
        assert_eq!(slider_val, 65);
        assert_eq!(numeric_val, 65);
        assert_eq!(bar_ratio, (65 * Q16_ONE as i64 / 100) as i32);
        assert_eq!(model.revision(), 1);
        assert!(model.take_changed());
        assert!(!model.take_changed());
    }

    #[test]
    fn repeated_same_value_does_not_notify() {
        let mut model = RangeModel::new(0, 100, 10, 30);
        assert!(!model.commit(30));
        assert_eq!(model.revision(), 0);
        assert!(!model.is_changed());

        assert!(model.commit(44)); // snaps to 40
        assert_eq!(model.value(), 40);
        assert_eq!(model.revision(), 1);
        assert!(model.take_changed());

        // Writing another value that snaps to the same 40 does not notify.
        assert!(!model.commit(37));
        assert_eq!(model.value(), 40);
        assert_eq!(model.revision(), 1);
        assert!(!model.is_changed());
    }

    #[test]
    fn silent_sync_updates_without_notification() {
        let mut model = RangeModel::new(0, 100, 1, 10);
        assert!(model.sync(50));
        assert_eq!(model.value(), 50);
        assert_eq!(model.revision(), 0);
        assert!(!model.is_changed());
        assert!(!model.sync(50));
    }

    #[test]
    fn shrinking_bounds_clamps_and_notifies_once() {
        let mut model = RangeModel::new(0, 100, 1, 80);
        assert!(model.set_bounds(0, 50));
        assert_eq!(model.value(), 50);
        assert_eq!(model.revision(), 1);
        assert!(model.take_changed());

        // Setting bounds that still contain the clamped value does not notify.
        assert!(!model.set_bounds(0, 60));
        assert_eq!(model.value(), 50);
        assert_eq!(model.revision(), 1);
        assert!(!model.is_changed());
    }

    #[test]
    fn non_divisible_endpoint_is_reachable() {
        let mut model = RangeModel::new(0, 10, 3, 0);
        assert!(model.commit(9));
        assert_eq!(model.value(), 9);
        assert!(model.commit(10));
        assert_eq!(model.value(), 10);
        assert_eq!(model.ratio_q16(), Q16_ONE as i32);
    }

    #[test]
    fn degenerate_bounds_return_zero_ratio() {
        let model = RangeModel::new(42, 10, 5, 100);
        assert_eq!(model.min(), 42);
        assert_eq!(model.max(), 42);
        assert_eq!(model.value(), 42);
        assert_eq!(model.ratio_q16(), 0);
    }
}
