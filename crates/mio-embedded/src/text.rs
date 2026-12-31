//! Zero-allocation, zero-`core::fmt` stack text buffer for bare-metal UI labels.
//!
//! Pulling `core::fmt` (`write!`) into a small MCU firmware typically adds 4–10 KB of formatting
//! vtables and padding code. [`FixedText`] formats strings, signed/unsigned integers, fixed-point
//! sensor values, and hex addresses directly into a `[u8; N]` stack array in ~150 bytes of code.

use core::fmt;
use core::str;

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

    /// Atomically appends a UTF-8 string slice; returns `false` and leaves the buffer
    /// unchanged if remaining capacity is insufficient.
    #[inline]
    pub fn try_push_str(&mut self, s: &str) -> bool {
        if s.len() > N.saturating_sub(self.len) {
            return false;
        }
        let end = self.len + s.len();
        self.buf[self.len..end].copy_from_slice(s.as_bytes());
        self.len = end;
        true
    }

    /// Atomically appends a single Unicode character; returns `false` and leaves the
    /// buffer unchanged if remaining capacity is insufficient.
    #[inline]
    pub fn try_push_char(&mut self, ch: char) -> bool {
        let mut tmp = [0u8; 4];
        self.try_push_str(ch.encode_utf8(&mut tmp))
    }

    /// Atomically appends a single ASCII byte (`0x00..=0x7F`); returns `false` and
    /// leaves the buffer unchanged if the byte is non-ASCII or capacity is full.
    #[inline]
    pub fn try_push_ascii(&mut self, byte: u8) -> bool {
        if !byte.is_ascii() || self.len >= N {
            return false;
        }
        self.buf[self.len] = byte;
        self.len += 1;
        true
    }

    /// Atomically appends an unsigned 32-bit decimal integer; returns `false` and
    /// leaves the buffer unchanged if remaining capacity is insufficient.
    pub fn try_push_u32(&mut self, mut value: u32) -> bool {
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
        let slice = &digits[idx..];
        if slice.len() > N.saturating_sub(self.len) {
            return false;
        }
        let end = self.len + slice.len();
        self.buf[self.len..end].copy_from_slice(slice);
        self.len = end;
        true
    }

    /// Atomically appends a signed 32-bit decimal integer; returns `false` and
    /// leaves the buffer unchanged if remaining capacity is insufficient.
    pub fn try_push_i32(&mut self, value: i32) -> bool {
        self.try_append(|t| {
            let sign_ok = if value < 0 {
                t.try_push_ascii(b'-')
            } else {
                true
            };
            sign_ok && t.try_push_u32(value.unsigned_abs())
        })
    }

    /// Atomically appends a fixed-point tenths value followed by a UTF-8 unit string
    /// (e.g. `(-425, "°C")` -> `"-42.5°C"`). Returns `false` and leaves the buffer
    /// unchanged if the combined text does not fit.
    pub fn try_push_fixed_1dp_unit(&mut self, tenths: i32, unit: &str) -> bool {
        self.try_append(|t| {
            let sign_ok = if tenths < 0 {
                t.try_push_ascii(b'-')
            } else {
                true
            };
            let abs = tenths.unsigned_abs();
            sign_ok
                && t.try_push_u32(abs / 10)
                && t.try_push_ascii(b'.')
                && t.try_push_ascii(b'0' + (abs % 10) as u8)
                && t.try_push_str(unit)
        })
    }

    /// Atomically runs `f` against this buffer, rolling back `len` and returning `false`
    /// if `f` returns `false`.
    #[inline]
    pub fn try_append<F>(&mut self, f: F) -> bool
    where
        F: FnOnce(&mut Self) -> bool,
    {
        let saved_len = self.len;
        if f(self) {
            true
        } else {
            self.len = saved_len;
            false
        }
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

/// Supported version for pre-shaped grapheme-aligned style span tables.
pub const STYLE_SPAN_FORMAT_VERSION: u16 = 1;

/// A single styled byte range inside a logical UTF-8 string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct StyleSpan {
    /// Inclusive UTF-8 byte offset (must be aligned to a cluster start).
    pub start_byte: u16,
    /// Exclusive UTF-8 byte offset (must be aligned to a cluster start or `text.len()`).
    pub end_byte: u16,
    /// Style or font-weight identifier (e.g. `0` = regular, `1` = bold).
    pub style_id: u16,
}

/// Validation errors returned when an MCU checks a [`StyleSpanTable`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum StyleSpanError {
    /// Table format version does not match [`STYLE_SPAN_FORMAT_VERSION`].
    UnsupportedVersion { found: u16, expected: u16 },
    /// A span has `start_byte > end_byte` or exceeds `text.len()`.
    OutOfBounds,
    /// A span boundary falls inside a UTF-8 codepoint or grapheme cluster.
    UnalignedBoundary,
    /// Spans overlap or leave a gap between `0..text.len()`.
    NonContiguous,
}

/// Pre-validated style span table paired with its logical text and cluster boundaries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StyleSpanTable<'a> {
    pub version: u16,
    pub text: &'a str,
    pub cluster_starts: &'a [u16],
    pub spans: &'a [StyleSpan],
}

impl<'a> StyleSpanTable<'a> {
    /// Returns the extra table metadata size in bytes (`cluster_starts` + `spans` + version header).
    #[inline]
    pub const fn extra_table_bytes(&self) -> usize {
        core::mem::size_of::<u16>()
            + core::mem::size_of_val(self.cluster_starts)
            + core::mem::size_of_val(self.spans)
    }

    /// Validates version, bounds, contiguity, and grapheme-cluster alignment.
    pub fn validate(&self) -> Result<(), StyleSpanError> {
        if self.version != STYLE_SPAN_FORMAT_VERSION {
            return Err(StyleSpanError::UnsupportedVersion {
                found: self.version,
                expected: STYLE_SPAN_FORMAT_VERSION,
            });
        }
        let text_len = self.text.len();
        if self.spans.is_empty() {
            return if text_len == 0 {
                Ok(())
            } else {
                Err(StyleSpanError::NonContiguous)
            };
        }
        let mut expected_start = 0u16;
        for &span in self.spans {
            let start = span.start_byte as usize;
            let end = span.end_byte as usize;
            if start > end || end > text_len {
                return Err(StyleSpanError::OutOfBounds);
            }
            if span.start_byte != expected_start {
                return Err(StyleSpanError::NonContiguous);
            }
            if !self.text.is_char_boundary(start) || !self.text.is_char_boundary(end) {
                return Err(StyleSpanError::UnalignedBoundary);
            }
            if !is_valid_boundary(start, text_len, self.cluster_starts)
                || !is_valid_boundary(end, text_len, self.cluster_starts)
            {
                return Err(StyleSpanError::UnalignedBoundary);
            }
            expected_start = span.end_byte;
        }
        if expected_start as usize != text_len {
            return Err(StyleSpanError::NonContiguous);
        }
        Ok(())
    }
}

#[inline]
fn is_valid_boundary(offset: usize, text_len: usize, cluster_starts: &[u16]) -> bool {
    if offset == text_len {
        return true;
    }
    let target = offset as u16;
    cluster_starts.binary_search(&target).is_ok()
}

/// Returns `true` if `ch` continues the preceding base character in a grapheme cluster
/// (combining marks, variation selectors, and zero-width joiners).
#[inline]
pub const fn is_cluster_continuation(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x0300..=0x036F   // Combining Diacritical Marks
            | 0x1AB0..=0x1AFF // Combining Diacritical Marks Extended
            | 0x1DC0..=0x1DFF // Combining Diacritical Marks Supplement
            | 0x20D0..=0x20FF // Combining Diacritical Marks for Symbols
            | 0xFE20..=0xFE2F // Combining Half Marks
            | 0xFE00..=0xFE0F // Variation Selectors
            | 0xE0100..=0xE01EF // Variation Selectors Supplement
            | 0x200D // Zero-Width Joiner (ZWJ)
    )
}

/// Writes UTF-8 byte offsets of every grapheme cluster start in `text` into `out`.
///
/// Returns the number of cluster starts written (truncated to `out.len()`).
pub fn collect_cluster_starts(text: &str, out: &mut [u16]) -> usize {
    let mut count = 0usize;
    let mut prev_was_zwj = false;
    for (byte_idx, ch) in text.char_indices() {
        let is_start = byte_idx == 0 || (!prev_was_zwj && !is_cluster_continuation(ch));
        if is_start {
            if count < out.len() {
                out[count] = byte_idx as u16;
                count += 1;
            } else {
                break;
            }
        }
        prev_was_zwj = ch == '\u{200D}';
    }
    count
}

/// Aligns a byte offset backwards to the start of its enclosing grapheme cluster.
pub fn align_to_cluster_start(text: &str, byte_offset: usize) -> usize {
    let clamped = byte_offset.min(text.len());
    if clamped == text.len() || clamped == 0 {
        return clamped;
    }
    let mut last_start = 0usize;
    let mut prev_was_zwj = false;
    for (byte_idx, ch) in text.char_indices() {
        let is_start = byte_idx == 0 || (!prev_was_zwj && !is_cluster_continuation(ch));
        if is_start {
            if byte_idx > clamped {
                break;
            }
            last_start = byte_idx;
        }
        prev_was_zwj = ch == '\u{200D}';
    }
    last_start
}

/// Aligns raw style spans so no style boundary splits inside a grapheme cluster.
///
/// Empty spans collapsed by alignment are skipped, keeping the logical text unchanged
/// and guaranteeing each cluster is covered at most once. Returns the number of spans written.
pub fn align_style_spans(text: &str, raw_spans: &[StyleSpan], out: &mut [StyleSpan]) -> usize {
    let mut count = 0usize;
    for &raw in raw_spans {
        let start = align_to_cluster_start(text, raw.start_byte as usize) as u16;
        let end = align_to_cluster_start(text, raw.end_byte as usize) as u16;
        if start >= end {
            continue;
        }
        if count < out.len() {
            out[count] = StyleSpan {
                start_byte: start,
                end_byte: end,
                style_id: raw.style_id,
            };
            count += 1;
        } else {
            break;
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combining_accent_stays_in_single_cluster() {
        let text = "e\u{0301}a"; // "é" (bytes 0..3) + "a" (bytes 3..4)
        let mut starts = [0u16; 8];
        let n = collect_cluster_starts(text, &mut starts);
        assert_eq!(&starts[..n], &[0, 3]);

        // Raw boundary at byte 1 (inside combining acute accent) snaps back to 0.
        let raw = [
            StyleSpan { start_byte: 0, end_byte: 1, style_id: 0 },
            StyleSpan { start_byte: 1, end_byte: 3, style_id: 1 },
            StyleSpan { start_byte: 3, end_byte: 4, style_id: 0 },
        ];
        let mut aligned = [StyleSpan { start_byte: 0, end_byte: 0, style_id: 0 }; 4];
        let m = align_style_spans(text, &raw, &mut aligned);
        assert_eq!(m, 2);
        assert_eq!(aligned[0], StyleSpan { start_byte: 0, end_byte: 3, style_id: 1 });
        assert_eq!(aligned[1], StyleSpan { start_byte: 3, end_byte: 4, style_id: 0 });

        let table = StyleSpanTable {
            version: STYLE_SPAN_FORMAT_VERSION,
            text,
            cluster_starts: &starts[..n],
            spans: &aligned[..m],
        };
        assert_eq!(table.validate(), Ok(()));
        assert_eq!(table.extra_table_bytes(), 2 + 2 * 2 + 2 * 6);
    }

    #[test]
    fn variation_selector_and_zwj_sequence_stay_intact() {
        let heart = "\u{2764}\u{FE0F}!"; // ❤️ (0..6) + ! (6..7)
        let mut starts = [0u16; 8];
        let n = collect_cluster_starts(heart, &mut starts);
        assert_eq!(&starts[..n], &[0, 6]);
        assert_eq!(align_to_cluster_start(heart, 3), 0);

        let dev = "\u{1F468}\u{200D}\u{1F4BB}x"; // 👨‍💻 (0..11) + x (11..12)
        let n = collect_cluster_starts(dev, &mut starts);
        assert_eq!(&starts[..n], &[0, 11]);
        assert_eq!(align_to_cluster_start(dev, 4), 0);
        assert_eq!(align_to_cluster_start(dev, 7), 0);
    }

    #[test]
    fn cjk_weight_switch_and_version_check() {
        let text = "\u{4F60}\u{597D}\u{4E16}\u{754C}"; // 4 CJK chars, 3 bytes each
        let mut starts = [0u16; 8];
        let n = collect_cluster_starts(text, &mut starts);
        assert_eq!(&starts[..n], &[0, 3, 6, 9]);

        let spans = [
            StyleSpan { start_byte: 0, end_byte: 6, style_id: 0 },
            StyleSpan { start_byte: 6, end_byte: 12, style_id: 1 },
        ];
        let table = StyleSpanTable {
            version: STYLE_SPAN_FORMAT_VERSION,
            text,
            cluster_starts: &starts[..n],
            spans: &spans,
        };
        assert_eq!(table.validate(), Ok(()));

        // Logical text reconstructed from spans is identical.
        let mut rebuilt = FixedText::<32>::new();
        for span in table.spans {
            rebuilt.push_str(&table.text[span.start_byte as usize..span.end_byte as usize]);
        }
        assert_eq!(rebuilt.as_str(), text);

        // Wrong version is rejected.
        let bad = StyleSpanTable { version: 99, ..table };
        assert_eq!(
            bad.validate(),
            Err(StyleSpanError::UnsupportedVersion { found: 99, expected: 1 })
        );
    }
}
