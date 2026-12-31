//! Zero-allocation, zero-`core::fmt` stack text buffer for bare-metal UI labels.
//!
//! Pulling `core::fmt` (`write!`) into a small MCU firmware typically adds 4–10 KB of formatting
//! vtables and padding code. [`FixedText`] formats strings, signed/unsigned integers, fixed-point
//! sensor values, and hex addresses directly into a `[u8; N]` stack array in ~150 bytes of code.

use core::fmt;
use core::str;

use crate::damage::DamageList;
use crate::IRect;

/// Stack-allocated UTF-8 string buffer of capacity `N` bytes.
#[derive(Clone, Copy)]
pub struct FixedText<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> Default for FixedText<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> PartialEq for FixedText<N> {
    fn eq(&self, other: &Self) -> bool {
        self.as_bytes() == other.as_bytes()
    }
}

impl<const N: usize> Eq for FixedText<N> {}

impl<const N: usize> fmt::Debug for FixedText<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

impl<const N: usize> fmt::Display for FixedText<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl<const N: usize> FixedText<N> {
    /// Creates an empty stack text buffer.
    #[inline]
    pub const fn new() -> Self {
        Self {
            buf: [0u8; N],
            len: 0,
        }
    }

    /// Resets length to zero.
    #[inline]
    pub fn clear(&mut self) {
        self.len = 0;
    }

    /// Current byte length.
    #[inline]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Maximum byte capacity `N`.
    #[inline]
    pub const fn capacity(&self) -> usize {
        N
    }

    /// Returns `true` when empty.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Raw UTF-8 bytes currently stored.
    #[inline]
    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    /// Views the buffer as `&str` (guaranteed valid UTF-8).
    #[inline]
    pub fn as_str(&self) -> &str {
        // Every write method preserves UTF-8 codepoint boundaries; `from_utf8` stays zero-unsafe
        // and eliminates any invalid-UTF-8 undefined behavior.
        str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }

    /// Appends a UTF-8 string slice, truncating cleanly on a codepoint boundary if capacity is reached.
    pub fn push_str(&mut self, s: &str) -> &mut Self {
        let avail = N.saturating_sub(self.len);
        if avail == 0 || s.is_empty() {
            return self;
        }
        let copy_len = if s.len() <= avail {
            s.len()
        } else {
            let mut end = avail;
            while end > 0 && !s.is_char_boundary(end) {
                end -= 1;
            }
            end
        };
        self.buf[self.len..self.len + copy_len].copy_from_slice(&s.as_bytes()[..copy_len]);
        self.len += copy_len;
        self
    }

    /// Appends a single Unicode character if it fits.
    pub fn push_char(&mut self, ch: char) -> &mut Self {
        let mut tmp = [0u8; 4];
        let encoded = ch.encode_utf8(&mut tmp);
        self.push_str(encoded)
    }

    /// Appends a single ASCII byte (`0x00..=0x7F`) if capacity allows.
    #[inline]
    pub fn push_ascii(&mut self, byte: u8) -> &mut Self {
        if byte.is_ascii() && self.len < N {
            self.buf[self.len] = byte;
            self.len += 1;
        }
        self
    }

    /// Appends an unsigned 32-bit decimal integer without pulling `core::fmt`.
    pub fn push_u32(&mut self, mut value: u32) -> &mut Self {
        let mut digits = [0u8; 10];
        let mut idx = digits.len();
        loop {
            idx -= 1;
            digits[idx] = b'0' + (value % 10) as u8;
            value /= 10;
            if value == 0 {
                break;
            }
        }
        for &b in &digits[idx..] {
            self.push_ascii(b);
        }
        self
    }

    /// Appends an unsigned 32-bit decimal integer left-padded to `min_width` with `pad_ascii`.
    pub fn push_u32_padded(&mut self, mut value: u32, min_width: u8, pad_ascii: u8) -> &mut Self {
        let pad = if pad_ascii.is_ascii() {
            pad_ascii
        } else {
            b' '
        };
        let mut digits = [0u8; 10];
        let mut idx = digits.len();
        loop {
            idx -= 1;
            digits[idx] = b'0' + (value % 10) as u8;
            value /= 10;
            if value == 0 {
                break;
            }
        }
        let count = digits.len() - idx;
        let width = (min_width as usize).min(16);
        for _ in count..width {
            self.push_ascii(pad);
        }
        for &b in &digits[idx..] {
            self.push_ascii(b);
        }
        self
    }

    /// Appends a signed 32-bit decimal integer without pulling `core::fmt`.
    pub fn push_i32(&mut self, value: i32) -> &mut Self {
        if value < 0 {
            self.push_ascii(b'-');
        }
        self.push_u32(value.unsigned_abs())
    }

    /// Appends a fixed-point tenths integer with 1 decimal place (e.g. `425` -> `"42.5"`, `-5` -> `"-0.5"`).
    pub fn push_fixed_1dp(&mut self, tenths: i32) -> &mut Self {
        if tenths < 0 {
            self.push_ascii(b'-');
        }
        let abs = tenths.unsigned_abs();
        self.push_u32(abs / 10);
        self.push_ascii(b'.');
        self.push_ascii(b'0' + (abs % 10) as u8)
    }

    /// Appends uppercase hexadecimal digits (up to `digits`, `1..=8`).
    pub fn push_hex_u32(&mut self, value: u32, digits: u8) -> &mut Self {
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        let count = (digits.clamp(1, 8)) as u32;
        for i in (0..count).rev() {
            let nibble = ((value >> (i * 4)) & 0xF) as usize;
            self.push_ascii(HEX[nibble]);
        }
        self
    }
}

impl<const N: usize> fmt::Write for FixedText<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let before = self.len;
        self.push_str(s);
        if self.len - before == s.len() {
            Ok(())
        } else {
            Err(fmt::Error)
        }
    }
}

/// Horizontal alignment of formatted digits inside fixed-width slots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DigitAlign {
    /// Align digits to the left slot, padding trailing slots with spaces.
    Left,
    /// Align digits to the right slot, padding leading slots with spaces.
    #[default]
    Right,
    /// Center digits within the slots, padding remaining slots with spaces.
    Center,
}

/// Fixed-slot tabular ASCII numeric buffer for flicker-free partial digit updates.
///
/// Each byte occupies a constant-width slot of size `(cell_w, cell_h)` so changing a single
/// digit (e.g. `09` -> `10`, voltage `3.30` -> `3.31`, or `-0.5` -> `0.5`) only marks the
/// modified slots as dirty via [`TabularDigits::diff_damage`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct TabularDigits<const N: usize> {
    slots: [u8; N],
    align: DigitAlign,
    overflow: bool,
}

impl<const N: usize> Default for TabularDigits<N> {
    fn default() -> Self {
        Self::new(DigitAlign::default())
    }
}

impl<const N: usize> fmt::Debug for TabularDigits<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TabularDigits")
            .field("text", &self.as_str())
            .field("align", &self.align)
            .field("overflow", &self.overflow)
            .finish()
    }
}

impl<const N: usize> TabularDigits<N> {
    /// Creates an empty fixed-slot buffer filled with ASCII spaces.
    #[inline]
    pub const fn new(align: DigitAlign) -> Self {
        Self {
            slots: [b' '; N],
            align,
            overflow: false,
        }
    }

    /// Places ASCII bytes into the `N` fixed slots according to `align`.
    ///
    /// If `bytes.len() > N`, sets `is_overflow()` to `true` and fills all slots with `'#'`
    /// so a truncated number is never misread.
    pub fn from_bytes(bytes: &[u8], align: DigitAlign) -> Self {
        let mut out = Self::new(align);
        if bytes.len() > N {
            out.slots = [b'#'; N];
            out.overflow = true;
            return out;
        }
        let start = match align {
            DigitAlign::Left => 0,
            DigitAlign::Right => N - bytes.len(),
            DigitAlign::Center => (N - bytes.len()) / 2,
        };
        for (i, &b) in bytes.iter().enumerate() {
            out.slots[start + i] = if b.is_ascii() { b } else { b'?' };
        }
        out
    }

    /// Formats an unsigned 32-bit integer into fixed slots.
    pub fn format_u32(value: u32, align: DigitAlign) -> Self {
        let mut tmp = FixedText::<16>::new();
        tmp.push_u32(value);
        Self::from_bytes(tmp.as_bytes(), align)
    }

    /// Formats an unsigned 32-bit integer left-padded with `'0'` to `width` digits (capped at `N`).
    pub fn format_u32_zero_padded(value: u32, width: usize, align: DigitAlign) -> Self {
        let mut tmp = FixedText::<24>::new();
        let min_w = width.min(16) as u8;
        tmp.push_u32_padded(value, min_w, b'0');
        Self::from_bytes(tmp.as_bytes(), align)
    }

    /// Formats a signed 32-bit integer into fixed slots.
    pub fn format_i32(value: i32, align: DigitAlign) -> Self {
        let mut tmp = FixedText::<16>::new();
        tmp.push_i32(value);
        Self::from_bytes(tmp.as_bytes(), align)
    }

    /// Formats a fixed-point signed integer with `decimals` fractional digits.
    ///
    /// For example, `format_fixed(330, 2, DigitAlign::Right)` produces `" 3.30"` (when `N == 5`),
    /// and `format_fixed(-5, 1, DigitAlign::Right)` produces `" -0.5"`.
    pub fn format_fixed(value: i32, decimals: u8, align: DigitAlign) -> Self {
        let mut tmp = FixedText::<24>::new();
        if value < 0 {
            tmp.push_ascii(b'-');
        }
        let abs = value.unsigned_abs();
        if decimals == 0 {
            tmp.push_u32(abs);
        } else {
            let dp = decimals.min(9) as u32;
            let scale = 10u32.pow(dp);
            tmp.push_u32(abs / scale);
            tmp.push_ascii(b'.');
            tmp.push_u32_padded(abs % scale, dp as u8, b'0');
        }
        Self::from_bytes(tmp.as_bytes(), align)
    }

    /// Returns the raw fixed-width slot array.
    #[inline]
    pub const fn slots(&self) -> &[u8; N] {
        &self.slots
    }

    /// Returns the fixed-width ASCII byte slice.
    #[inline]
    pub const fn as_bytes(&self) -> &[u8] {
        &self.slots
    }

    /// Views the fixed slots as `&str` (guaranteed valid ASCII/UTF-8).
    #[inline]
    pub fn as_str(&self) -> &str {
        str::from_utf8(&self.slots).unwrap_or("")
    }

    /// Returns the slot alignment.
    #[inline]
    pub const fn align(&self) -> DigitAlign {
        self.align
    }

    /// Returns `true` if the formatted value did not fit within `N` slots.
    #[inline]
    pub const fn is_overflow(&self) -> bool {
        self.overflow
    }

    /// Counts how many fixed slots differ between `self` and `next`.
    #[inline]
    pub fn changed_count(&self, next: &Self) -> usize {
        self.slots
            .iter()
            .zip(next.slots.iter())
            .filter(|(a, b)| a != b)
            .count()
    }

    /// Computes minimal physical dirty rectangles for slots that differ between `self` and `next`.
    ///
    /// Returns an empty `DamageList` when `self` and `next` have identical slot contents or when
    /// `cell_w <= 0 || cell_h <= 0`. Adjacent changed slots are merged by [`DamageList::push`].
    pub fn diff_damage<const D: usize>(
        &self,
        next: &Self,
        origin_x: i32,
        origin_y: i32,
        cell_w: i32,
        cell_h: i32,
    ) -> DamageList<D> {
        let mut damage = DamageList::new();
        if cell_w <= 0 || cell_h <= 0 {
            return damage;
        }
        for i in 0..N {
            if self.slots[i] != next.slots[i] {
                let x = origin_x.saturating_add((i as i32).saturating_mul(cell_w));
                damage.push(IRect::new(x, origin_y, cell_w, cell_h));
            }
        }
        damage
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_rollover_09_to_10() {
        let prev = TabularDigits::<2>::format_u32_zero_padded(9, 2, DigitAlign::Right);
        let next = TabularDigits::<2>::format_u32_zero_padded(10, 2, DigitAlign::Right);
        assert_eq!(prev.as_str(), "09");
        assert_eq!(next.as_str(), "10");
        assert_eq!(prev.changed_count(&next), 2);
        let dmg = prev.diff_damage::<4>(&next, 10, 20, 6, 8);
        // Adjacent slots [10,16) and [16,22) merge into [10,22).
        assert_eq!(dmg.as_slice(), &[IRect::new(10, 20, 12, 8)]);
    }

    #[test]
    fn single_digit_and_equal_input_zero_damage() {
        let prev = TabularDigits::<4>::format_u32_zero_padded(1234, 4, DigitAlign::Right);
        let same = TabularDigits::<4>::format_u32_zero_padded(1234, 4, DigitAlign::Right);
        let next = TabularDigits::<4>::format_u32_zero_padded(1235, 4, DigitAlign::Right);

        assert!(prev.diff_damage::<4>(&same, 0, 0, 6, 8).is_empty());
        assert_eq!(prev.changed_count(&same), 0);

        let dmg = prev.diff_damage::<4>(&next, 0, 0, 6, 8);
        assert_eq!(dmg.as_slice(), &[IRect::new(18, 0, 6, 8)]);
    }

    #[test]
    fn negative_crossing_zero() {
        let neg = TabularDigits::<5>::format_fixed(-5, 1, DigitAlign::Right);
        let zero = TabularDigits::<5>::format_fixed(0, 1, DigitAlign::Right);
        let pos = TabularDigits::<5>::format_fixed(5, 1, DigitAlign::Right);
        assert_eq!(neg.as_str(), " -0.5");
        assert_eq!(zero.as_str(), "  0.0");
        assert_eq!(pos.as_str(), "  0.5");

        // Crossing -0.5 -> 0.5 only touches sign slot (1).
        let dmg_sign = neg.diff_damage::<4>(&pos, 0, 0, 6, 8);
        assert_eq!(dmg_sign.as_slice(), &[IRect::new(6, 0, 6, 8)]);

        // Crossing -0.5 -> 0.0 touches sign slot (1) and tenths slot (4).
        let dmg = neg.diff_damage::<4>(&zero, 0, 0, 6, 8);
        assert_eq!(dmg.len(), 2);
        assert_eq!(
            dmg.as_slice(),
            &[IRect::new(6, 0, 6, 8), IRect::new(24, 0, 6, 8)]
        );
    }

    #[test]
    fn decimal_digit_change() {
        let prev = TabularDigits::<5>::format_fixed(330, 2, DigitAlign::Right);
        let next = TabularDigits::<5>::format_fixed(331, 2, DigitAlign::Right);
        assert_eq!(prev.as_str(), " 3.30");
        assert_eq!(next.as_str(), " 3.31");
        let dmg = prev.diff_damage::<4>(&next, 10, 0, 6, 10);
        assert_eq!(dmg.as_slice(), &[IRect::new(34, 0, 6, 10)]);
    }

    #[test]
    fn overflow_fills_hashes_and_updates_all_slots() {
        let ok = TabularDigits::<4>::format_u32(9999, DigitAlign::Right);
        let over = TabularDigits::<4>::format_u32(10000, DigitAlign::Right);
        assert!(!ok.is_overflow());
        assert!(over.is_overflow());
        assert_eq!(over.as_str(), "####");

        let dmg = ok.diff_damage::<4>(&over, 0, 0, 6, 8);
        assert_eq!(dmg.as_slice(), &[IRect::new(0, 0, 24, 8)]);
    }

    #[test]
    fn alignment_modes() {
        let left = TabularDigits::<5>::format_u32(42, DigitAlign::Left);
        let right = TabularDigits::<5>::format_u32(42, DigitAlign::Right);
        let center = TabularDigits::<5>::format_u32(42, DigitAlign::Center);
        assert_eq!(left.as_str(), "42   ");
        assert_eq!(right.as_str(), "   42");
        assert_eq!(center.as_str(), " 42  ");
    }

    #[test]
    fn full_redraw_equivalence_no_ghosting() {
        let cell_w = 6;
        let origin_x = 4;
        let origin_y = 2;
        let cell_h = 8;
        let samples = [
            TabularDigits::<5>::format_fixed(-123, 1, DigitAlign::Right),
            TabularDigits::<5>::format_fixed(-5, 1, DigitAlign::Right),
            TabularDigits::<5>::format_fixed(0, 1, DigitAlign::Right),
            TabularDigits::<5>::format_fixed(5, 1, DigitAlign::Right),
            TabularDigits::<5>::format_fixed(99, 1, DigitAlign::Right),
            TabularDigits::<5>::format_fixed(100, 1, DigitAlign::Right),
            TabularDigits::<5>::format_fixed(10000, 1, DigitAlign::Right),
        ];

        for prev in &samples {
            for next in &samples {
                let mut buf = *prev.slots();
                let dmg = prev.diff_damage::<8>(next, origin_x, origin_y, cell_w, cell_h);
                if prev == next {
                    assert!(dmg.is_empty());
                }
                for rect in dmg.as_slice() {
                    let s0 = ((rect.x0 - origin_x) / cell_w) as usize;
                    let s1 = ((rect.x1 - origin_x) / cell_w) as usize;
                    buf[s0..s1].copy_from_slice(&next.slots()[s0..s1]);
                }
                assert_eq!(&buf, next.slots());
            }
        }
    }
}
