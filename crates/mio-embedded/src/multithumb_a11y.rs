//! Accessible semantics for dual-thumb range sliders (WAI-ARIA APG `slider-multithumb`).
//!
//! Each thumb is exported as its own semantic node with a stable identity
//! ([`ThumbId::Lower`] / [`ThumbId::Upper`]), independent label, and dynamically
//! constrained adjustable range `[value_min, value_max]`. Moving one thumb
//! immediately updates the peer thumb's adjustable bound.
//!
//! This module is strictly `#![no_std]`, zero-heap, and uses no `unsafe` code.

/// Stable semantic identity of a thumb in a dual-thumb range slider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ThumbId {
    /// Lower-bound thumb (always first in keyboard/semantic order).
    Lower,
    /// Upper-bound thumb (always second in keyboard/semantic order).
    Upper,
}

/// Visual layout direction for a horizontal range slider.
///
/// Reversed (RTL) layout never swaps thumb identity or semantic focus order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum LayoutDirection {
    /// Left-to-right: lower thumb visually on the left.
    #[default]
    Ltr,
    /// Right-to-left: lower thumb visually on the right.
    Rtl,
}

/// Semantic snapshot for a single thumb node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ThumbA11yNode {
    /// Stable identity of this thumb.
    pub id: ThumbId,
    /// Accessible name for this thumb.
    pub label: &'static str,
    /// Current value of this thumb.
    pub value_now: i32,
    /// Dynamic minimum value currently allowed for this thumb.
    pub value_min: i32,
    /// Dynamic maximum value currently allowed for this thumb.
    pub value_max: i32,
    /// Nominal step increment for keyboard adjustments.
    pub step: i32,
    /// Stable keyboard/focus order index (`0` for lower, `1` for upper).
    pub tab_order: u8,
    /// Current visual layout direction.
    pub direction: LayoutDirection,
}

/// Dual-thumb slider accessibility state with dynamic mutual range constraints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct MultithumbSliderA11y {
    bounds_min: i32,
    bounds_max: i32,
    min_gap: i32,
    step: i32,
    lower: i32,
    upper: i32,
    lower_label: &'static str,
    upper_label: &'static str,
    direction: LayoutDirection,
}

impl MultithumbSliderA11y {
    /// Creates a new dual-thumb accessible slider model.
    ///
    /// Bounds are normalized so `bounds_min <= bounds_max`, `min_gap` is clamped
    /// to `0..=(bounds_max - bounds_min)`, `step` is at least `1`, and initial
    /// values are clamped to respect both the bounds and `min_gap`.
    #[allow(clippy::too_many_arguments)]
    pub const fn new(
        bounds_min: i32,
        bounds_max: i32,
        min_gap: i32,
        step: i32,
        initial_lower: i32,
        initial_upper: i32,
        lower_label: &'static str,
        upper_label: &'static str,
    ) -> Self {
        let (min, max) = if bounds_min <= bounds_max {
            (bounds_min, bounds_max)
        } else {
            (bounds_max, bounds_min)
        };
        let span = max.saturating_sub(min);
        let gap = clamp_i32(min_gap, 0, span);
        let step = if step < 1 { 1 } else { step };

        let lower = clamp_i32(initial_lower, min, max.saturating_sub(gap));
        let upper = clamp_i32(initial_upper, lower.saturating_add(gap), max);

        Self {
            bounds_min: min,
            bounds_max: max,
            min_gap: gap,
            step,
            lower,
            upper,
            lower_label,
            upper_label,
            direction: LayoutDirection::Ltr,
        }
    }

    /// Returns the stable keyboard/semantic focus order (`[Lower, Upper]`).
    #[inline]
    pub const fn focus_order(&self) -> [ThumbId; 2] {
        [ThumbId::Lower, ThumbId::Upper]
    }

    /// Returns the current visual layout direction.
    #[inline]
    pub const fn layout_direction(&self) -> LayoutDirection {
        self.direction
    }

    /// Sets the visual layout direction without changing thumb identity or focus order.
    #[inline]
    pub fn set_layout_direction(&mut self, direction: LayoutDirection) {
        self.direction = direction;
    }

    /// Returns `true` when both thumbs share the exact same value.
    #[inline]
    pub const fn is_coincident(&self) -> bool {
        self.lower == self.upper
    }

    /// Returns the minimum allowed gap between lower and upper thumbs.
    #[inline]
    pub const fn min_gap(&self) -> i32 {
        self.min_gap
    }

    /// Updates `min_gap`, clamped to `0..=span`, and re-clamps thumb values
    /// while preserving thumb identity (`lower <= upper`).
    pub fn set_min_gap(&mut self, min_gap: i32) {
        let span = self.bounds_max.saturating_sub(self.bounds_min);
        self.min_gap = clamp_i32(min_gap, 0, span);
        if self.upper.saturating_sub(self.lower) < self.min_gap {
            let max_lower = self.bounds_max.saturating_sub(self.min_gap);
            self.lower = clamp_i32(self.lower, self.bounds_min, max_lower);
            self.upper = clamp_i32(
                self.lower.saturating_add(self.min_gap),
                self.bounds_min.saturating_add(self.min_gap),
                self.bounds_max,
            );
        }
    }

    /// Returns the dynamic adjustable `(min, max)` range for `id`.
    #[inline]
    pub const fn adjustable_range(&self, id: ThumbId) -> (i32, i32) {
        match id {
            ThumbId::Lower => {
                let max = self.upper.saturating_sub(self.min_gap);
                let max = if max < self.bounds_min {
                    self.bounds_min
                } else {
                    max
                };
                (self.bounds_min, max)
            }
            ThumbId::Upper => {
                let min = self.lower.saturating_add(self.min_gap);
                let min = if min > self.bounds_max {
                    self.bounds_max
                } else {
                    min
                };
                (min, self.bounds_max)
            }
        }
    }

    /// Returns the semantic node snapshot for the specified thumb identity.
    #[inline]
    pub const fn node(&self, id: ThumbId) -> ThumbA11yNode {
        let (value_min, value_max) = self.adjustable_range(id);
        match id {
            ThumbId::Lower => ThumbA11yNode {
                id: ThumbId::Lower,
                label: self.lower_label,
                value_now: self.lower,
                value_min,
                value_max,
                step: self.step,
                tab_order: 0,
                direction: self.direction,
            },
            ThumbId::Upper => ThumbA11yNode {
                id: ThumbId::Upper,
                label: self.upper_label,
                value_now: self.upper,
                value_min,
                value_max,
                step: self.step,
                tab_order: 1,
                direction: self.direction,
            },
        }
    }

    /// Exports both semantic nodes in stable identity order (`[Lower, Upper]`).
    #[inline]
    pub const fn nodes(&self) -> [ThumbA11yNode; 2] {
        [self.node(ThumbId::Lower), self.node(ThumbId::Upper)]
    }

    /// Sets the value of `id`, clamped to its current dynamic adjustable range.
    ///
    /// Returns the new value of `id`.
    pub fn set_thumb_value(&mut self, id: ThumbId, value: i32) -> i32 {
        let (min, max) = self.adjustable_range(id);
        let clamped = clamp_i32(value, min, max);
        match id {
            ThumbId::Lower => self.lower = clamped,
            ThumbId::Upper => self.upper = clamped,
        }
        clamped
    }

    /// Steps the value of `id` by `delta_steps * step`, clamped to its current
    /// dynamic adjustable range.
    ///
    /// Returns the new value of `id`.
    pub fn step_thumb(&mut self, id: ThumbId, delta_steps: i32) -> i32 {
        let current = match id {
            ThumbId::Lower => self.lower,
            ThumbId::Upper => self.upper,
        };
        let delta = delta_steps.saturating_mul(self.step);
        self.set_thumb_value(id, current.saturating_add(delta))
    }
}

#[inline]
const fn clamp_i32(value: i32, min: i32, max: i32) -> i32 {
    if value < min {
        min
    } else if value > max {
        max
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_lower_immediately_updates_upper_min() {
        let mut slider = MultithumbSliderA11y::new(0, 100, 10, 5, 20, 80, "Min price", "Max price");

        let [lo, hi] = slider.nodes();
        assert_eq!(lo.id, ThumbId::Lower);
        assert_eq!(lo.label, "Min price");
        assert_eq!((lo.value_min, lo.value_now, lo.value_max), (0, 20, 70));
        assert_eq!(hi.id, ThumbId::Upper);
        assert_eq!(hi.label, "Max price");
        assert_eq!((hi.value_min, hi.value_now, hi.value_max), (30, 80, 100));

        assert_eq!(slider.set_thumb_value(ThumbId::Lower, 50), 50);
        let hi_after = slider.node(ThumbId::Upper);
        assert_eq!(hi_after.value_min, 60);
        assert_eq!(hi_after.value_now, 80);

        // Moving upper down clamps lower's maximum immediately.
        assert_eq!(slider.set_thumb_value(ThumbId::Upper, 65), 65);
        assert_eq!(slider.node(ThumbId::Lower).value_max, 55);
    }

    #[test]
    fn coincident_thumbs_preserve_identity_and_order() {
        let mut slider = MultithumbSliderA11y::new(0, 100, 0, 1, 50, 50, "Start", "End");
        assert!(slider.is_coincident());
        assert_eq!(slider.focus_order(), [ThumbId::Lower, ThumbId::Upper]);

        // Operating on Upper moves only Upper, never Lower.
        assert_eq!(slider.step_thumb(ThumbId::Upper, 10), 60);
        assert_eq!(slider.node(ThumbId::Lower).value_now, 50);
        assert_eq!(slider.node(ThumbId::Upper).value_now, 60);
        assert!(!slider.is_coincident());

        // Operating on Lower clamps at Upper when min_gap == 0.
        assert_eq!(slider.set_thumb_value(ThumbId::Lower, 90), 60);
        assert!(slider.is_coincident());
    }

    #[test]
    fn reversed_layout_and_min_gap_change_keep_order_and_identity() {
        let mut slider = MultithumbSliderA11y::new(0, 100, 5, 5, 45, 50, "From", "To");
        slider.set_layout_direction(LayoutDirection::Rtl);

        assert_eq!(slider.layout_direction(), LayoutDirection::Rtl);
        assert_eq!(slider.focus_order(), [ThumbId::Lower, ThumbId::Upper]);
        let [lo, hi] = slider.nodes();
        assert_eq!((lo.tab_order, hi.tab_order), (0, 1));
        assert_eq!((lo.direction, hi.direction), (LayoutDirection::Rtl, LayoutDirection::Rtl));

        // Increasing min_gap forces re-clamp while preserving identity.
        slider.set_min_gap(30);
        let [lo, hi] = slider.nodes();
        assert_eq!(lo.id, ThumbId::Lower);
        assert_eq!(hi.id, ThumbId::Upper);
        assert!(hi.value_now - lo.value_now >= 30);
        assert_eq!(lo.value_max, hi.value_now - 30);
        assert_eq!(hi.value_min, lo.value_now + 30);
    }

    #[test]
    fn operations_clamp_to_dynamic_range() {
        let mut slider = MultithumbSliderA11y::new(10, 50, 10, 5, 20, 40, "Low", "High");
        assert_eq!(slider.set_thumb_value(ThumbId::Lower, 999), 30);
        assert_eq!(slider.set_thumb_value(ThumbId::Upper, -100), 40);
        assert_eq!(slider.step_thumb(ThumbId::Lower, 10), 30);
        assert_eq!(slider.step_thumb(ThumbId::Upper, -10), 40);
    }
}
