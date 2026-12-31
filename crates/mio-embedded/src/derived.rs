//! Fixed-slot derived state projection and cross-frame change filtering.
//!
//! Isolates high-frequency inputs (such as scroll offsets or sensor readings)
//! from low-frequency UI dependents by projecting inputs into a derived value
//! and notifying only when the derived value actually changes across frames.

/// A single fixed slot that caches the last notified derived value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct DerivedSlot<T> {
    value: Option<T>,
    eval_count: u32,
    notify_count: u32,
}

impl<T> Default for DerivedSlot<T> {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl<T> DerivedSlot<T> {
    /// Creates an empty, unsubscribed slot.
    #[inline]
    pub const fn new() -> Self {
        Self {
            value: None,
            eval_count: 0,
            notify_count: 0,
        }
    }

    /// Returns the last notified derived value, if subscribed.
    #[inline]
    pub const fn get(&self) -> Option<&T> {
        self.value.as_ref()
    }

    /// Returns `true` if the slot currently holds a subscribed value.
    #[inline]
    pub const fn is_active(&self) -> bool {
        self.value.is_some()
    }

    /// Number of times `update` or `set` evaluated a candidate value.
    #[inline]
    pub const fn eval_count(&self) -> u32 {
        self.eval_count
    }

    /// Number of times the slot emitted a notification (including initial subscription).
    #[inline]
    pub const fn notify_count(&self) -> u32 {
        self.notify_count
    }

    /// Removes the subscription and clears the cached value and counters.
    #[inline]
    pub fn remove(&mut self) {
        self.value = None;
        self.eval_count = 0;
        self.notify_count = 0;
    }

    /// Stores a new derived value directly and returns `true` if this is the
    /// initial subscription or the value changed from the previous one.
    #[inline]
    pub fn set(&mut self, next: T) -> bool
    where
        T: PartialEq,
    {
        self.eval_count = self.eval_count.saturating_add(1);
        let changed = match self.value.as_ref() {
            Some(prev) => prev != &next,
            None => true,
        };
        if changed {
            self.value = Some(next);
            self.notify_count = self.notify_count.saturating_add(1);
        }
        changed
    }

    /// Projects `input` into a derived value and notifies only if it changed.
    ///
    /// Returns `true` on initial subscription or when `project(input)` differs
    /// from the previously notified value.
    #[inline]
    pub fn update<I, F>(&mut self, input: I, project: F) -> bool
    where
        T: PartialEq,
        F: FnOnce(I) -> T,
    {
        self.set(project(input))
    }
}

/// Fixed-capacity table of [`DerivedSlot`] entries with zero heap allocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DerivedTable<T: Copy, const N: usize> {
    slots: [DerivedSlot<T>; N],
}

impl<T: Copy, const N: usize> Default for DerivedTable<T, N> {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Copy, const N: usize> DerivedTable<T, N> {
    /// Creates a new table with all `N` slots initially empty.
    #[inline]
    pub const fn new() -> Self {
        Self {
            slots: [DerivedSlot::new(); N],
        }
    }

    /// Returns the fixed slot capacity `N`.
    #[inline]
    pub const fn capacity(&self) -> usize {
        N
    }

    /// Returns the number of currently active (subscribed) slots.
    pub fn active_count(&self) -> usize {
        let mut count = 0;
        let mut i = 0;
        while i < N {
            if self.slots[i].is_active() {
                count += 1;
            }
            i += 1;
        }
        count
    }

    /// Returns a reference to the slot at `index`, if in bounds.
    #[inline]
    pub fn slot(&self, index: usize) -> Option<&DerivedSlot<T>> {
        self.slots.get(index)
    }

    /// Returns the last notified value for `index`, if in bounds and active.
    #[inline]
    pub fn get(&self, index: usize) -> Option<&T> {
        self.slots.get(index).and_then(DerivedSlot::get)
    }

    /// Projects `input` into slot `index` and returns `true` if dependents
    /// should be notified. Returns `false` if `index >= N`.
    #[inline]
    pub fn update<I, F>(&mut self, index: usize, input: I, project: F) -> bool
    where
        T: PartialEq,
        F: FnOnce(I) -> T,
    {
        match self.slots.get_mut(index) {
            Some(slot) => slot.update(input, project),
            None => false,
        }
    }

    /// Removes the subscription at `index`. Returns `true` if it was active.
    #[inline]
    pub fn remove(&mut self, index: usize) -> bool {
        match self.slots.get_mut(index) {
            Some(slot) if slot.is_active() => {
                slot.remove();
                true
            }
            _ => false,
        }
    }
}

/// Quantizes a floating-point input to an `i32` bucket of size `step`.
///
/// Non-finite inputs or non-positive steps map to `0`.
/// This is `#![no_std]`-compatible and avoids `libm`.
#[inline]
pub fn quantize_f32(value: f32, step: f32) -> i32 {
    if !value.is_finite() || !step.is_finite() || step <= 0.0 {
        return 0;
    }
    let scaled = value / step;
    if !scaled.is_finite() {
        return 0;
    }
    let rounded = if scaled >= 0.0 {
        scaled + 0.5
    } else {
        scaled - 0.5
    };
    if rounded >= i32::MAX as f32 {
        i32::MAX
    } else if rounded <= i32::MIN as f32 {
        i32::MIN
    } else {
        rounded as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn threshold_crossing_1000_samples() {
        let mut slot: DerivedSlot<bool> = DerivedSlot::new();
        let threshold = 120i32;

        let mut expected_changes = 0u32;
        let mut prev: Option<bool> = None;
        let mut notifications = 0u32;

        for i in 0..1000i32 {
            // Triangle wave oscillating between 0 and 240, crossing threshold repeatedly.
            let phase = i % 480;
            let offset = if phase < 240 { phase } else { 480 - phase };
            let visible = offset >= threshold;
            if prev != Some(visible) {
                expected_changes += 1;
                prev = Some(visible);
            }
            if slot.update(offset, |y| y >= threshold) {
                notifications += 1;
            }
        }

        assert_eq!(slot.eval_count(), 1000);
        assert_eq!(notifications, expected_changes);
        assert_eq!(slot.notify_count(), expected_changes);
        // 1000 samples with period 480 crossing at 120 and 360 -> far fewer than 1000.
        assert!(notifications < 10);
    }

    #[test]
    fn subscribe_remove_rebuild_lifecycle() {
        let mut table: DerivedTable<i32, 4> = DerivedTable::new();
        assert_eq!(table.capacity(), 4);
        assert_eq!(table.active_count(), 0);
        assert_eq!(table.get(0), None);

        // Initial subscription always notifies.
        assert!(table.update(0, 10, |x| x));
        assert_eq!(table.get(0), Some(&10));
        assert_eq!(table.active_count(), 1);
        // Same value is filtered.
        assert!(!table.update(0, 10, |x| x));
        assert_eq!(table.slot(0).unwrap().notify_count(), 1);
        assert_eq!(table.slot(0).unwrap().eval_count(), 2);

        // Remove clears slot and resets counters.
        assert!(table.remove(0));
        assert!(!table.remove(0));
        assert_eq!(table.active_count(), 0);
        assert_eq!(table.get(0), None);
        assert_eq!(table.slot(0).unwrap().eval_count(), 0);
        assert_eq!(table.slot(0).unwrap().notify_count(), 0);

        // Rebuild notifies again even for the same value.
        assert!(table.update(0, 10, |x| x));
        assert_eq!(table.slot(0).unwrap().notify_count(), 1);
        assert_eq!(table.slot(0).unwrap().eval_count(), 1);

        // Out-of-bounds slot is a safe no-op.
        assert!(!table.update(9, 42, |x| x));
        assert!(!table.remove(9));
        assert_eq!(table.get(9), None);
    }

    #[test]
    fn float_quantization_filters_jitter() {
        let mut slot: DerivedSlot<i32> = DerivedSlot::new();
        let samples = [0.0_f32, 0.04, -0.04, 0.09, 0.11, 0.14, 0.21, f32::NAN, 0.0];
        let mut notifications = 0u32;
        for s in samples {
            if slot.update(s, |v| quantize_f32(v, 0.1)) {
                notifications += 1;
            }
        }
        // Quantized sequence: [0, 0, 0, 1, 1, 1, 2, 0, 0] -> changes at index 0, 3, 6, 7.
        assert_eq!(notifications, 4);
        assert_eq!(slot.get(), Some(&0));
        assert_eq!(quantize_f32(1.0, 0.0), 0);
        assert_eq!(quantize_f32(f32::INFINITY, 1.0), 0);
    }
}
