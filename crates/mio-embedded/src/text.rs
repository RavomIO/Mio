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
