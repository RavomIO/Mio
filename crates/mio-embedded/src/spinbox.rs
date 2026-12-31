//! Fixed-point, digit-focused spinbox editor for rotary encoders.
//!
//! Inspired by LVGL Spinbox: the currently focused decimal digit determines the
//! adjustment step (`10^digit`), so large values can be changed quickly without
//! spinning hundreds of detents.
//!
//! Values are stored as signed `i32` integers scaled by `10^decimals` (e.g. with
//! `decimals = 2`, `999` represents `9.99` and `-125` represents `-1.25`).
//! Strictly `#![no_std]` with zero heap allocation and saturating arithmetic.

/// Maximum number of decimal digits supported by [`Spinbox`].
pub const MAX_SPINBOX_DIGITS: u8 = 9;

/// Powers of ten for `0..=9` to avoid loops or overflow at runtime.
const POW10: [i32; 10] = [
    1,
    10,
    100,
    1_000,
    10_000,
    100_000,
    1_000_000,
    10_000_000,
    100_000_000,
    1_000_000_000,
];

/// Fixed-point digit-focused numeric input with transactional edit/cancel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Spinbox {
    value: i32,
    saved: i32,
    min: i32,
    max: i32,
    digits: u8,
    decimals: u8,
    digit: u8,
    editing: bool,
}

impl Spinbox {
    /// Creates a new spinbox with scaled integer `value`, `[min, max]` bounds,
    /// total decimal `digits` (`1..=9`), and fractional `decimals` (`0..=digits`).
    ///
    /// If `min > max`, the bounds are swapped. Initial `value` is clamped into
    /// `[min, max]`. Focus starts at digit `0` (least significant digit).
    #[must_use]
    pub const fn new(value: i32, min: i32, max: i32, digits: u8, decimals: u8) -> Self {
        let (lo, hi) = if min <= max { (min, max) } else { (max, min) };
        let d = if digits == 0 {
            1
        } else if digits > MAX_SPINBOX_DIGITS {
            MAX_SPINBOX_DIGITS
        } else {
            digits
        };
        let dec = if decimals > d { d } else { decimals };
        let clamped = clamp_i32(value, lo, hi);
        Self {
            value: clamped,
            saved: clamped,
            min: lo,
            max: hi,
            digits: d,
            decimals: dec,
            digit: 0,
            editing: false,
        }
    }

    /// Returns the current scaled integer value.
    #[inline]
    #[must_use]
    pub const fn value(&self) -> i32 {
        self.value
    }

    /// Returns the minimum allowed scaled value.
    #[inline]
    #[must_use]
    pub const fn min(&self) -> i32 {
        self.min
    }

    /// Returns the maximum allowed scaled value.
    #[inline]
    #[must_use]
    pub const fn max(&self) -> i32 {
        self.max
    }

    /// Returns the total configured digit count (`1..=9`).
    #[inline]
    #[must_use]
    pub const fn digits(&self) -> u8 {
        self.digits
    }

    /// Returns the number of fractional decimal places (`0..=digits`).
    #[inline]
    #[must_use]
    pub const fn decimals(&self) -> u8 {
        self.decimals
    }

    /// Returns the currently focused digit index (`0` = least significant).
    #[inline]
    #[must_use]
    pub const fn digit(&self) -> u8 {
        self.digit
    }

    /// Returns `true` when an edit transaction is active.
    #[inline]
    #[must_use]
    pub const fn is_editing(&self) -> bool {
        self.editing
    }

    /// Returns the step size (`10^digit`) for the currently focused digit.
    #[inline]
    #[must_use]
    pub const fn step(&self) -> i32 {
        let idx = if (self.digit as usize) < POW10.len() {
            self.digit as usize
        } else {
            POW10.len() - 1
        };
        POW10[idx]
    }

    /// Begins an edit transaction, snapshotting the current value for [`cancel`].
    #[inline]
    pub fn begin_edit(&mut self) {
        if !self.editing {
            self.saved = self.value;
            self.editing = true;
        }
    }

    /// Commits the current value and exits edit mode.
    #[inline]
    pub fn commit(&mut self) {
        self.saved = self.value;
        self.editing = false;
    }

    /// Cancels the edit transaction, restoring the value from before [`begin_edit`].
    #[inline]
    pub fn cancel(&mut self) {
        if self.editing {
            self.value = self.saved;
            self.editing = false;
        }
    }

    /// Moves focus one digit to the left (more significant), clamped at `digits - 1`.
    #[inline]
    pub fn move_left(&mut self) {
        let max_digit = self.digits - 1;
        if self.digit < max_digit {
            self.digit += 1;
        }
    }

    /// Moves focus one digit to the right (less significant), clamped at `0`.
    #[inline]
    pub fn move_right(&mut self) {
        if self.digit > 0 {
            self.digit -= 1;
        }
    }

    /// Sets the focused digit index, clamped into `0..=digits - 1`.
    #[inline]
    pub fn set_digit(&mut self, digit: u8) {
        let max_digit = self.digits - 1;
        self.digit = digit.min(max_digit);
    }

    /// Increments the value by one step of the currently focused digit.
    #[inline]
    pub fn increment(&mut self) -> i32 {
        self.adjust(1)
    }

    /// Decrements the value by one step of the currently focused digit.
    #[inline]
    pub fn decrement(&mut self) -> i32 {
        self.adjust(-1)
    }

    /// Adjusts the value by `delta_steps * step()`, using saturating arithmetic
    /// and clamping into `[min, max]`. Handles carry, borrow, and zero crossing.
    pub fn adjust(&mut self, delta_steps: i32) -> i32 {
        let delta = delta_steps.saturating_mul(self.step());
        self.value = clamp_i32(self.value.saturating_add(delta), self.min, self.max);
        self.value
    }

    /// Formats the current value into `buf` with leading zeros, optional `-` sign
    /// (always emitted when negative, omitted when non-negative), and a `.`
    /// decimal separator when `decimals > 0`. Returns the number of bytes written.
    pub fn format_to(&self, buf: &mut [u8]) -> usize {
        let mut pos = 0usize;
        let abs = self.value.unsigned_abs();
        let show_sign = self.value < 0;
        let int_digits = (self.digits - self.decimals) as usize;
        let dec_digits = self.decimals as usize;

        if show_sign {
            if pos >= buf.len() {
                return pos;
            }
            buf[pos] = b'-';
            pos += 1;
        }

        // Write digits from most significant to least significant with leading zeros.
        let total = int_digits + dec_digits;
        let mut i = total;
        while i > 0 {
            i -= 1;
            let div = if i < POW10.len() {
                POW10[i] as u32
            } else {
                POW10[POW10.len() - 1] as u32
            };
            let ch = b'0' + ((abs / div) % 10) as u8;
            if pos >= buf.len() {
                return pos;
            }
            buf[pos] = ch;
            pos += 1;
            if dec_digits > 0 && i == dec_digits {
                if pos >= buf.len() {
                    return pos;
                }
                buf[pos] = b'.';
                pos += 1;
            }
        }
        pos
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
    fn carry_from_9_99_to_10_00_and_cross_zero() {
        let mut sb = Spinbox::new(999, -9999, 9999, 4, 2);
        sb.begin_edit();
        assert_eq!(sb.increment(), 1000);

        let mut buf = [0u8; 16];
        let n = sb.format_to(&mut buf);
        assert_eq!(&buf[..n], b"10.00");

        // Move to ones digit (index 2 => step 100 = 1.00) and decrement across zero.
        sb.set_digit(2);
        assert_eq!(sb.step(), 100);
        assert_eq!(sb.adjust(-11), -100);

        let n = sb.format_to(&mut buf);
        assert_eq!(&buf[..n], b"-01.00");
    }

    #[test]
    fn step_sizes_and_digit_navigation_clamp() {
        let mut sb = Spinbox::new(0, -99999, 99999, 5, 2);
        assert_eq!(sb.digit(), 0);
        assert_eq!(sb.step(), 1);

        sb.move_right();
        assert_eq!(sb.digit(), 0);

        sb.move_left();
        assert_eq!(sb.digit(), 1);
        assert_eq!(sb.step(), 10);

        sb.move_left();
        assert_eq!(sb.digit(), 2);
        assert_eq!(sb.step(), 100);

        sb.set_digit(99);
        assert_eq!(sb.digit(), 4);
        assert_eq!(sb.step(), 10_000);
    }

    #[test]
    fn min_max_bounds_do_not_overflow() {
        let mut sb = Spinbox::new(i32::MAX - 5, i32::MIN, i32::MAX, 9, 0);
        sb.set_digit(8);
        assert_eq!(sb.increment(), i32::MAX);

        let mut sb_neg = Spinbox::new(i32::MIN + 5, i32::MIN, i32::MAX, 9, 0);
        sb_neg.set_digit(8);
        assert_eq!(sb_neg.decrement(), i32::MIN);
    }

    #[test]
    fn cancel_restores_original_value_and_commit_persists() {
        let mut sb = Spinbox::new(250, -1000, 1000, 4, 2);
        sb.begin_edit();
        assert!(sb.is_editing());
        sb.set_digit(2);
        assert_eq!(sb.increment(), 350);
        sb.cancel();
        assert!(!sb.is_editing());
        assert_eq!(sb.value(), 250);

        sb.begin_edit();
        assert_eq!(sb.increment(), 350);
        sb.commit();
        assert!(!sb.is_editing());
        assert_eq!(sb.value(), 350);
    }
}
