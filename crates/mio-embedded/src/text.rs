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

/// Policy for handling line breaks (`'\n'` / `'\r'`) during checked single-line edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NewlinePolicy {
    /// Reject any replacement containing `'\n'` or `'\r'`.
    #[default]
    Reject,
    /// Allow line breaks in the replacement text.
    Allow,
}

/// Reason a checked text replacement or selection update was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditRejectReason {
    /// Range is out of bounds, inverted (`start > end`), or splits a UTF-8 codepoint.
    InvalidRange,
    /// Replacement contains `'\n'` or `'\r'` while [`NewlinePolicy::Reject`] is active.
    NewlineNotAllowed,
    /// Resulting UTF-8 byte length would exceed the fixed buffer capacity `N`.
    ByteCapacityExceeded,
    /// Resulting Unicode scalar value count would exceed `max_chars`.
    CharLimitExceeded,
}

/// Byte-offset selection inside a UTF-8 buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TextSelection {
    pub anchor: usize,
    pub cursor: usize,
}

impl TextSelection {
    /// Creates a selection from `anchor` to `cursor`.
    #[inline]
    pub const fn new(anchor: usize, cursor: usize) -> Self {
        Self { anchor, cursor }
    }

    /// Creates a collapsed caret selection at `cursor`.
    #[inline]
    pub const fn collapsed(cursor: usize) -> Self {
        Self {
            anchor: cursor,
            cursor,
        }
    }

    /// Returns the ordered byte range `(start, end)`.
    #[inline]
    pub const fn range(&self) -> (usize, usize) {
        if self.anchor <= self.cursor {
            (self.anchor, self.cursor)
        } else {
            (self.cursor, self.anchor)
        }
    }

    /// Returns `true` when the selection is collapsed.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.anchor == self.cursor
    }
}

/// Fixed-capacity single-line UTF-8 text editor that validates replacements before mutating state.
///
/// Rejected edits leave the text, selection, cursor, and change counter completely unchanged.
/// Successful edits emit exactly one change increment.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct SingleLineEditor<const N: usize> {
    text: FixedText<N>,
    selection: TextSelection,
    max_chars: Option<usize>,
    newline_policy: NewlinePolicy,
    change_count: u32,
}

impl<const N: usize> Default for SingleLineEditor<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> fmt::Debug for SingleLineEditor<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SingleLineEditor")
            .field("text", &self.text)
            .field("selection", &self.selection)
            .field("max_chars", &self.max_chars)
            .field("newline_policy", &self.newline_policy)
            .field("change_count", &self.change_count)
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

impl<const N: usize> SingleLineEditor<N> {
    /// Creates an empty single-line editor with [`NewlinePolicy::Reject`] and no char limit.
    #[inline]
    pub const fn new() -> Self {
        Self {
            text: FixedText::new(),
            selection: TextSelection::collapsed(0),
            max_chars: None,
            newline_policy: NewlinePolicy::Reject,
            change_count: 0,
        }
    }

    /// Sets a maximum Unicode scalar value (`char`) count for accepted content.
    #[inline]
    pub const fn with_max_chars(mut self, max_chars: usize) -> Self {
        self.max_chars = Some(max_chars);
        self
    }

    /// Sets the newline policy for replacements.
    #[inline]
    pub const fn with_newline_policy(mut self, policy: NewlinePolicy) -> Self {
        self.newline_policy = policy;
        self
    }

    /// Current text slice.
    #[inline]
    pub fn as_str(&self) -> &str {
        self.text.as_str()
    }

    /// Current byte length.
    #[inline]
    pub const fn len(&self) -> usize {
        self.text.len()
    }

    /// Returns `true` when the text is empty.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Fixed UTF-8 byte capacity `N`.
    #[inline]
    pub const fn capacity(&self) -> usize {
        N
    }

    /// Current selection (`anchor`, `cursor`).
    #[inline]
    pub const fn selection(&self) -> TextSelection {
        self.selection
    }

    /// Current cursor byte offset.
    #[inline]
    pub const fn cursor(&self) -> usize {
        self.selection.cursor
    }

    /// Number of accepted edits emitted so far.
    #[inline]
    pub const fn change_count(&self) -> u32 {
        self.change_count
    }

    /// Updates the selection after validating bounds and UTF-8 codepoint boundaries.
    pub fn set_selection(&mut self, anchor: usize, cursor: usize) -> Result<(), EditRejectReason> {
        let s = self.text.as_str();
        if anchor > s.len() || cursor > s.len() || !s.is_char_boundary(anchor) || !s.is_char_boundary(cursor) {
            return Err(EditRejectReason::InvalidRange);
        }
        self.selection = TextSelection::new(anchor, cursor);
        Ok(())
    }

    /// Validates replacing byte range `start..end` with `replacement` without mutating state.
    pub fn validate_replace(
        &self,
        start: usize,
        end: usize,
        replacement: &str,
    ) -> Result<(usize, usize), EditRejectReason> {
        let current = self.text.as_str();
        if start > end
            || end > current.len()
            || !current.is_char_boundary(start)
            || !current.is_char_boundary(end)
        {
            return Err(EditRejectReason::InvalidRange);
        }
        if matches!(self.newline_policy, NewlinePolicy::Reject)
            && replacement.bytes().any(|b| b == b'\n' || b == b'\r')
        {
            return Err(EditRejectReason::NewlineNotAllowed);
        }
        let prefix_len = start;
        let suffix_len = current.len() - end;
        let new_bytes = prefix_len
            .checked_add(replacement.len())
            .and_then(|v| v.checked_add(suffix_len))
            .ok_or(EditRejectReason::ByteCapacityExceeded)?;
        if new_bytes > N {
            return Err(EditRejectReason::ByteCapacityExceeded);
        }
        if let Some(limit) = self.max_chars {
            let new_chars = current[..start].chars().count()
                + replacement.chars().count()
                + current[end..].chars().count();
            if new_chars > limit {
                return Err(EditRejectReason::CharLimitExceeded);
            }
        }
        Ok((new_bytes, start + replacement.len()))
    }

    /// Replaces the current selection atomically after pre-validating the entire edit.
    pub fn replace_selection(&mut self, replacement: &str) -> Result<(), EditRejectReason> {
        let (start, end) = self.selection.range();
        self.replace_range(start, end, replacement)
    }

    /// Replaces byte range `start..end` atomically after pre-validating the entire edit.
    ///
    /// On success, places a collapsed cursor at the end of `replacement` and increments
    /// `change_count` by 1. On error, text, selection, cursor, and `change_count` are untouched.
    pub fn replace_range(
        &mut self,
        start: usize,
        end: usize,
        replacement: &str,
    ) -> Result<(), EditRejectReason> {
        let (new_len, new_cursor) = self.validate_replace(start, end, replacement)?;
        let old_len = self.text.len;
        let tail_start = end;
        let rep_end = start + replacement.len();
        if rep_end != tail_start {
            self.text.buf.copy_within(tail_start..old_len, rep_end);
        }
        if !replacement.is_empty() {
            self.text.buf[start..rep_end].copy_from_slice(replacement.as_bytes());
        }
        self.text.len = new_len;
        self.selection = TextSelection::collapsed(new_cursor);
        self.change_count = self.change_count.wrapping_add(1);
        Ok(())
    }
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

    #[test]
    fn replace_multibyte_exact_fit_and_single_change() {
        let mut editor = SingleLineEditor::<12>::new().with_max_chars(4);
        assert_eq!(editor.replace_selection("你好"), Ok(()));
        assert_eq!(editor.as_str(), "你好");
        assert_eq!(editor.change_count(), 1);
        assert_eq!(editor.selection(), TextSelection::collapsed(6));

        // Select "好" (bytes 3..6) and replace with "中文" (6 bytes, 2 chars).
        // Total = 3 + 6 = 9 bytes (<= 12) and 1 + 2 = 3 chars (<= 4).
        assert_eq!(editor.set_selection(3, 6), Ok(()));
        assert_eq!(editor.replace_selection("中文"), Ok(()));
        assert_eq!(editor.as_str(), "你中文");
        assert_eq!(editor.cursor(), 9);
        assert_eq!(editor.change_count(), 2);

        // Append exact remaining capacity: 3 bytes ("好" -> 12 bytes, 4 chars).
        assert_eq!(editor.replace_selection("好"), Ok(()));
        assert_eq!(editor.as_str(), "你中文好");
        assert_eq!(editor.len(), 12);
        assert_eq!(editor.change_count(), 3);
    }

    #[test]
    fn replace_overflow_preserves_text_selection_and_cursor() {
        let mut editor = SingleLineEditor::<10>::new();
        assert_eq!(editor.replace_selection("ab你好"), Ok(())); // 2 + 6 = 8 bytes
        assert_eq!(editor.set_selection(2, 5), Ok(())); // select "你" (3 bytes)
        let prev_sel = editor.selection();
        let prev_changes = editor.change_count();

        // Replacing 3 bytes with 6 bytes would yield 11 bytes (> 10).
        assert_eq!(
            editor.replace_selection("中文"),
            Err(EditRejectReason::ByteCapacityExceeded)
        );
        assert_eq!(editor.as_str(), "ab你好");
        assert_eq!(editor.selection(), prev_sel);
        assert_eq!(editor.cursor(), prev_sel.cursor);
        assert_eq!(editor.change_count(), prev_changes);
    }

    #[test]
    fn replace_rejects_char_limit_and_preserves_state() {
        let mut editor = SingleLineEditor::<32>::new().with_max_chars(4);
        assert_eq!(editor.replace_selection("abcd"), Ok(()));
        assert_eq!(editor.set_selection(1, 3), Ok(())); // select "bc"
        assert_eq!(
            editor.replace_selection("xyz"),
            Err(EditRejectReason::CharLimitExceeded)
        );
        assert_eq!(editor.as_str(), "abcd");
        assert_eq!(editor.selection(), TextSelection::new(1, 3));
        assert_eq!(editor.change_count(), 1);
    }

    #[test]
    fn replace_rejects_newlines_by_default() {
        let mut editor = SingleLineEditor::<32>::new();
        assert_eq!(editor.replace_selection("hello"), Ok(()));
        assert_eq!(editor.set_selection(1, 4), Ok(()));

        assert_eq!(
            editor.replace_selection("a\nb"),
            Err(EditRejectReason::NewlineNotAllowed)
        );
        assert_eq!(
            editor.replace_selection("a\rb"),
            Err(EditRejectReason::NewlineNotAllowed)
        );
        assert_eq!(editor.as_str(), "hello");
        assert_eq!(editor.selection(), TextSelection::new(1, 4));
        assert_eq!(editor.change_count(), 1);
    }

    #[test]
    fn invalid_range_and_non_char_boundary_rejected() {
        let mut editor = SingleLineEditor::<16>::new();
        assert_eq!(editor.replace_selection("中文"), Ok(()));
        assert_eq!(
            editor.set_selection(0, 1),
            Err(EditRejectReason::InvalidRange)
        );
        assert_eq!(
            editor.replace_range(1, 3, "x"),
            Err(EditRejectReason::InvalidRange)
        );
        assert_eq!(
            editor.replace_range(3, 0, "x"),
            Err(EditRejectReason::InvalidRange)
        );
        assert_eq!(editor.as_str(), "中文");
        assert_eq!(editor.change_count(), 1);
    }
}
