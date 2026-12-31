//! Synchronized integer vector conversion and interpolation for composite animated values.
//!
//! Inspired by Jetpack Compose's value-based `AnimationVector` conversion: composite values such
//! as [`IRect`] and [`Insets`] share a single Q16 progress sample across all components, preventing
//! phase drift between position and size while keeping memory overhead to a single slot and zero
//! heap allocation.
//!
//! # Rounding, Negative Values, and Saturation Rules
//!
//! - Component interpolation uses [`lerp_i32_q16_saturating`]:
//!   - `t_q16 == 0` returns `from` verbatim.
//!   - `t_q16 == Q16_ONE_I32` returns `to` verbatim.
//!   - Intermediate values round half toward `+∞` (`+ 32_768`, then arithmetic right shift by 16)
//!     and saturate to `i32::MIN..=i32::MAX`.
//! - [`IRect`] converts to `[x0, y0, width, height]`. On reconstruction, negative `width`/`height`
//!   are clamped to `0`, and `x1`/`y1` are computed with `saturating_add`.
//! - [`Insets`] converts to `[top, right, bottom, left]`. Negative values are preserved as signed
//!   `i32` insets (callers that require non-negative padding may clamp before or after sampling).

use crate::IRect;
use crate::motion::fixed::{FixedEasing, Q16_ONE, Q16_ONE_I32};

/// Conversion between a composite value type and a fixed-length `[i32; N]` integer vector.
pub trait AnimVector<const N: usize>: Copy + Sized {
    /// Converts `self` into its `N` integer components.
    fn to_vector(self) -> [i32; N];

    /// Reconstructs `Self` from `N` integer components, applying domain clamping or saturation.
    fn from_vector(vector: [i32; N]) -> Self;
}

impl<const N: usize> AnimVector<N> for [i32; N] {
    #[inline]
    fn to_vector(self) -> [i32; N] {
        self
    }

    #[inline]
    fn from_vector(vector: [i32; N]) -> Self {
        vector
    }
}

impl AnimVector<4> for IRect {
    #[inline]
    fn to_vector(self) -> [i32; 4] {
        [self.x0, self.y0, self.width(), self.height()]
    }

    #[inline]
    fn from_vector([x, y, w, h]: [i32; 4]) -> Self {
        Self::new(x, y, w, h)
    }
}

/// Four-edge integer insets (top, right, bottom, left) in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Insets {
    /// Top inset.
    pub top: i32,
    /// Right inset.
    pub right: i32,
    /// Bottom inset.
    pub bottom: i32,
    /// Left inset.
    pub left: i32,
}

impl Insets {
    /// Creates insets from individual edge values.
    #[inline]
    pub const fn new(top: i32, right: i32, bottom: i32, left: i32) -> Self {
        Self {
            top,
            right,
            bottom,
            left,
        }
    }

    /// Creates uniform insets on all four sides.
    #[inline]
    pub const fn all(value: i32) -> Self {
        Self::new(value, value, value, value)
    }

    /// Creates symmetric horizontal and vertical insets.
    #[inline]
    pub const fn symmetric(horizontal: i32, vertical: i32) -> Self {
        Self::new(vertical, horizontal, vertical, horizontal)
    }
}

impl AnimVector<4> for Insets {
    #[inline]
    fn to_vector(self) -> [i32; 4] {
        [self.top, self.right, self.bottom, self.left]
    }

    #[inline]
    fn from_vector([top, right, bottom, left]: [i32; 4]) -> Self {
        Self::new(top, right, bottom, left)
    }
}

/// Linearly interpolates between `from` and `to` at signed Q16 progress `t_q16` (`65536 == 1.0`),
/// guaranteeing exact endpoints and saturating to `i32` bounds on overshoot or wide ranges.
#[inline]
pub const fn lerp_i32_q16_saturating(from: i32, to: i32, t_q16: i32) -> i32 {
    if t_q16 == 0 {
        return from;
    }
    if t_q16 == Q16_ONE_I32 {
        return to;
    }
    let delta = (to as i128) - (from as i128);
    let interp = (from as i128) + ((delta * (t_q16 as i128) + 32_768) >> 16);
    if interp > i32::MAX as i128 {
        i32::MAX
    } else if interp < i32::MIN as i128 {
        i32::MIN
    } else {
        interp as i32
    }
}

/// Samples all `N` components of a composite value at the exact same Q16 progress `t_q16`.
///
/// Performs zero heap allocation and guarantees that `t_q16 == 0` yields `from` and
/// `t_q16 == Q16_ONE_I32` yields `to` (subject to domain clamping in [`AnimVector::from_vector`]).
#[inline]
pub fn sample_vector_q16<T: AnimVector<N>, const N: usize>(from: T, to: T, t_q16: i32) -> T {
    let from_v = from.to_vector();
    let to_v = to.to_vector();
    let mut out = [0i32; N];
    let mut i = 0;
    while i < N {
        out[i] = lerp_i32_q16_saturating(from_v[i], to_v[i], t_q16);
        i += 1;
    }
    T::from_vector(out)
}

/// Zero-heap, single-slot synchronized transition for any [`AnimVector`] value.
///
/// Compared to animating each scalar component in its own slot (which occupies `N` slots),
/// `VectorTransition` stores one timeline (`duration_ms`, `elapsed_ms`, `easing`) and guarantees
/// all `N` components advance in exact phase on late frames and reversals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VectorTransition<T: AnimVector<N>, const N: usize> {
    from: [i32; N],
    to: [i32; N],
    easing: FixedEasing,
    duration_ms: u32,
    elapsed_ms: u32,
    _marker: core::marker::PhantomData<T>,
}

impl<T: AnimVector<N>, const N: usize> VectorTransition<T, N> {
    /// Creates a new synchronized transition from `from` to `to`.
    ///
    /// A `duration_ms` of `0` snaps immediately to `to`.
    #[inline]
    pub fn new(from: T, to: T, duration_ms: u32, easing: FixedEasing) -> Self {
        Self {
            from: from.to_vector(),
            to: to.to_vector(),
            easing,
            duration_ms,
            elapsed_ms: 0,
            _marker: core::marker::PhantomData,
        }
    }

    /// Returns the number of timeline slots used (`1`, vs `N` when components are stored separately).
    #[inline]
    pub const fn slot_count(&self) -> usize {
        1
    }

    /// Returns the number of scalar slots saved compared to animating each component independently.
    #[inline]
    pub const fn slots_saved_vs_scalar(&self) -> usize {
        N.saturating_sub(1)
    }

    /// Advances the shared timeline by `dt_ms` (saturating at `duration_ms`) and returns the value.
    #[inline]
    pub fn step(&mut self, dt_ms: u32) -> T {
        self.elapsed_ms = self.elapsed_ms.saturating_add(dt_ms).min(self.duration_ms);
        self.value()
    }

    /// Reverses direction in place from the current sampled vector back toward `from`.
    ///
    /// Preserves phase across all components so no component jumps or lags behind another.
    #[inline]
    pub fn reverse(&mut self) {
        let current = self.value().to_vector();
        let old_from = self.from;
        self.from = current;
        self.to = old_from;
        self.elapsed_ms = 0;
    }

    /// Returns the current eased Q16 progress (`65536 == 1.0`).
    #[inline]
    pub fn progress_q16(&self) -> i32 {
        if self.duration_ms == 0 || self.elapsed_ms >= self.duration_ms {
            return Q16_ONE_I32;
        }
        if self.elapsed_ms == 0 {
            return 0;
        }
        let raw_t = (((self.elapsed_ms as u64) * (Q16_ONE as u64)) / (self.duration_ms as u64))
            .min(Q16_ONE as u64) as u32;
        self.easing.at_signed(raw_t)
    }

    /// Samples the current value without mutating state.
    #[inline]
    pub fn value(&self) -> T {
        let t_q16 = self.progress_q16();
        let mut out = [0i32; N];
        let mut i = 0;
        while i < N {
            out[i] = lerp_i32_q16_saturating(self.from[i], self.to[i], t_q16);
            i += 1;
        }
        T::from_vector(out)
    }

    /// Returns `true` when the transition has reached its target.
    #[inline]
    pub const fn is_done(&self) -> bool {
        self.duration_ms == 0 || self.elapsed_ms >= self.duration_ms
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn next_u32(state: &mut u32) -> u32 {
        let mut x = *state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        *state = x;
        x
    }

    #[test]
    fn random_endpoints_exact_start_and_end() {
        let mut seed = 0x1234_5678u32;
        for _ in 0..200 {
            let from = IRect::new(
                (next_u32(&mut seed) % 4000) as i32 - 2000,
                (next_u32(&mut seed) % 4000) as i32 - 2000,
                (next_u32(&mut seed) % 1000) as i32,
                (next_u32(&mut seed) % 1000) as i32,
            );
            let to = IRect::new(
                (next_u32(&mut seed) % 4000) as i32 - 2000,
                (next_u32(&mut seed) % 4000) as i32 - 2000,
                (next_u32(&mut seed) % 1000) as i32,
                (next_u32(&mut seed) % 1000) as i32,
            );
            assert_eq!(sample_vector_q16(from, to, 0), from);
            assert_eq!(sample_vector_q16(from, to, Q16_ONE_I32), to);

            let in_from = Insets::new(
                (next_u32(&mut seed) % 200) as i32 - 100,
                (next_u32(&mut seed) % 200) as i32 - 100,
                (next_u32(&mut seed) % 200) as i32 - 100,
                (next_u32(&mut seed) % 200) as i32 - 100,
            );
            let in_to = Insets::new(
                (next_u32(&mut seed) % 200) as i32 - 100,
                (next_u32(&mut seed) % 200) as i32 - 100,
                (next_u32(&mut seed) % 200) as i32 - 100,
                (next_u32(&mut seed) % 200) as i32 - 100,
            );
            assert_eq!(sample_vector_q16(in_from, in_to, 0), in_from);
            assert_eq!(sample_vector_q16(in_from, in_to, Q16_ONE_I32), in_to);
        }
    }

    #[test]
    fn late_frame_and_reverse_keep_all_components_in_phase() {
        let from = IRect::new(0, 10, 100, 50);
        let to = IRect::new(100, 110, 200, 150);
        let mut tr = VectorTransition::new(from, to, 200, FixedEasing::Linear);

        // Late frame jumps directly to midpoint (100 ms of 200 ms).
        let mid = tr.step(100);
        assert_eq!(mid, IRect::new(50, 60, 150, 100));
        assert!(!tr.is_done());

        // Reverse from midpoint back toward `from`.
        tr.reverse();
        assert_eq!(tr.value(), mid);
        let rev_mid = tr.step(100);
        assert_eq!(rev_mid, IRect::new(25, 35, 125, 75));
        let rev_end = tr.step(100);
        assert_eq!(rev_end, from);
        assert!(tr.is_done());
    }

    #[test]
    fn rect_width_and_height_never_negative_even_on_overshoot() {
        let from = IRect::new(10, 20, 20, 10);
        let to = IRect::new(10, 20, 0, 0);
        // Overshoot past 1.0 would yield negative w/h without clamping.
        let overshot = sample_vector_q16(from, to, Q16_ONE_I32 * 2);
        assert_eq!(overshot.width(), 0);
        assert_eq!(overshot.height(), 0);
        assert!(overshot.is_empty());

        let direct = IRect::from_vector([5, 6, -12, -3]);
        assert_eq!(direct.width(), 0);
        assert_eq!(direct.height(), 0);
    }

    #[test]
    fn saturating_lerp_prevents_overflow() {
        assert_eq!(
            lerp_i32_q16_saturating(i32::MIN, i32::MAX, Q16_ONE_I32 * 2),
            i32::MAX
        );
        assert_eq!(
            lerp_i32_q16_saturating(i32::MAX, i32::MIN, Q16_ONE_I32 * 2),
            i32::MIN
        );
    }

    #[test]
    fn single_slot_reduces_slot_count_vs_scalar() {
        let tr = VectorTransition::new(
            IRect::new(0, 0, 10, 10),
            IRect::new(20, 20, 40, 40),
            120,
            FixedEasing::EaseOut,
        );
        assert_eq!(tr.slot_count(), 1);
        assert_eq!(tr.slots_saved_vs_scalar(), 3);
    }
}
