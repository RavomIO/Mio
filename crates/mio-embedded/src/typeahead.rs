//! Timeout-aware fixed-buffer typeahead prefix jumping for option lists.
//!
//! Follows the WAI-ARIA APG listbox typeahead pattern:
//! - Accumulates typed characters in a fixed-size UTF-8 buffer (no heap).
//! - Resets the buffer when idle time reaches `timeout_ms`.
//! - Repeated identical characters cycle to the next matching enabled item.
//! - Only moves the highlight index; never filters or mutates the option list.

/// Default UTF-8 byte capacity for the typeahead prefix buffer.
pub const DEFAULT_TYPEAHEAD_CAPACITY: usize = 32;

/// Default inactivity timeout in milliseconds before the prefix buffer resets.
pub const DEFAULT_TYPEAHEAD_TIMEOUT_MS: u64 = 500;

/// Optional matching strategy for [`Typeahead`].
pub trait TypeaheadMatcher {
    /// Returns `true` if `label` matches the current typeahead `query`.
    fn matches(&self, query: &str, label: &str) -> bool;
}

/// Default prefix matcher: ASCII case-insensitive, exact for multi-byte UTF-8.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AsciiPrefixMatcher;

impl TypeaheadMatcher for AsciiPrefixMatcher {
    fn matches(&self, query: &str, label: &str) -> bool {
        if query.is_empty() {
            return false;
        }
        let mut q_chars = query.chars();
        let mut l_chars = label.chars();
        loop {
            match (q_chars.next(), l_chars.next()) {
                (None, _) => return true,
                (Some(_), None) => return false,
                (Some(q), Some(l)) => {
                    if !chars_eq_ignore_ascii_case(q, l) {
                        return false;
                    }
                }
            }
        }
    }
}

#[inline]
fn chars_eq_ignore_ascii_case(a: char, b: char) -> bool {
    if a.is_ascii() && b.is_ascii() {
        a.eq_ignore_ascii_case(&b)
    } else {
        a == b
    }
}

/// Fixed-capacity, zero-heap typeahead state for keyboard-driven option lists.
///
/// The buffer stores valid UTF-8 up to `N` bytes and never splits a multi-byte
/// character when full.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Typeahead<const N: usize = DEFAULT_TYPEAHEAD_CAPACITY> {
    buf: [u8; N],
    len: usize,
    last_input_ms: Option<u64>,
    timeout_ms: u64,
}

impl<const N: usize> Default for Typeahead<N> {
    fn default() -> Self {
        Self::with_default_timeout()
    }
}

impl<const N: usize> Typeahead<N> {
    /// Creates a new typeahead buffer with the given inactivity timeout (ms).
    pub const fn new(timeout_ms: u64) -> Self {
        Self {
            buf: [0; N],
            len: 0,
            last_input_ms: None,
            timeout_ms,
        }
    }

    /// Creates a new typeahead buffer with [`DEFAULT_TYPEAHEAD_TIMEOUT_MS`].
    pub const fn with_default_timeout() -> Self {
        Self::new(DEFAULT_TYPEAHEAD_TIMEOUT_MS)
    }

    /// Returns the configured inactivity timeout in milliseconds.
    #[inline]
    pub const fn timeout_ms(&self) -> u64 {
        self.timeout_ms
    }

    /// Updates the inactivity timeout in milliseconds.
    #[inline]
    pub fn set_timeout_ms(&mut self, timeout_ms: u64) {
        self.timeout_ms = timeout_ms;
    }

    /// Returns the current prefix query as a UTF-8 string slice.
    #[inline]
    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }

    /// Returns the current byte length of the prefix buffer.
    #[inline]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` if the prefix buffer is empty.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Clears the prefix buffer and timestamp.
    #[inline]
    pub fn reset(&mut self) {
        self.len = 0;
        self.last_input_ms = None;
    }

    /// Resets the buffer if `now_ms - last_input_ms >= timeout_ms`.
    /// Returns `true` if a timeout reset occurred.
    pub fn check_timeout(&mut self, now_ms: u64) -> bool {
        if let Some(last) = self.last_input_ms
            && now_ms.saturating_sub(last) >= self.timeout_ms
        {
            self.reset();
            return true;
        }
        false
    }

    /// Appends `ch` to the prefix buffer after checking for timeout.
    ///
    /// Returns `false` if the buffer does not have enough remaining bytes to
    /// hold the full UTF-8 encoding of `ch` (the buffer is left intact).
    pub fn push_char(&mut self, ch: char, now_ms: u64) -> bool {
        self.check_timeout(now_ms);
        let needed = ch.len_utf8();
        if self.len.saturating_add(needed) > N {
            self.last_input_ms = Some(now_ms);
            return false;
        }
        let encoded = ch.encode_utf8(&mut self.buf[self.len..]);
        self.len += encoded.len();
        self.last_input_ms = Some(now_ms);
        true
    }

    /// If the buffer contains only repeated copies of a single character
    /// (ASCII case-insensitive), returns that character.
    pub fn repeated_char(&self) -> Option<char> {
        let mut chars = self.as_str().chars();
        let first = chars.next()?;
        if chars.all(|c| chars_eq_ignore_ascii_case(first, c)) {
            Some(first)
        } else {
            None
        }
    }

    /// Finds the next matching enabled item index using [`AsciiPrefixMatcher`].
    pub fn find_next<F, E>(
        &self,
        current: Option<usize>,
        item_count: usize,
        label_at: F,
        is_enabled: E,
    ) -> Option<usize>
    where
        F: Fn(usize) -> &'static str,
        E: Fn(usize) -> bool,
    {
        self.find_next_with(&AsciiPrefixMatcher, current, item_count, label_at, is_enabled)
    }

    /// Finds the next matching enabled item index using a custom `matcher`.
    ///
    /// When the buffer is a repeated single character (length > 1), matching
    /// uses that single character and starts searching strictly after `current`,
    /// wrapping around to index `0`.
    pub fn find_next_with<M, F, E>(
        &self,
        matcher: &M,
        current: Option<usize>,
        item_count: usize,
        label_at: F,
        is_enabled: E,
    ) -> Option<usize>
    where
        M: TypeaheadMatcher,
        F: Fn(usize) -> &'static str,
        E: Fn(usize) -> bool,
    {
        if item_count == 0 || self.is_empty() {
            return None;
        }

        let query = self.as_str();
        let is_cycle = query.chars().count() > 1 && self.repeated_char().is_some();

        let mut single_buf = [0u8; 4];
        let effective_query = if is_cycle {
            let ch = self.repeated_char()?;
            ch.encode_utf8(&mut single_buf)
        } else {
            query
        };

        let start = if is_cycle {
            match current {
                Some(idx) if idx < item_count => (idx + 1) % item_count,
                _ => 0,
            }
        } else {
            match current {
                Some(idx) if idx < item_count => idx,
                _ => 0,
            }
        };

        for offset in 0..item_count {
            let idx = (start + offset) % item_count;
            if !is_enabled(idx) {
                continue;
            }
            if matcher.matches(effective_query, label_at(idx)) {
                return Some(idx);
            }
        }
        None
    }

    /// Feeds a typed character and returns the new highlighted index (if any)
    /// using [`AsciiPrefixMatcher`].
    pub fn handle_char<F, E>(
        &mut self,
        ch: char,
        now_ms: u64,
        current: Option<usize>,
        item_count: usize,
        label_at: F,
        is_enabled: E,
    ) -> Option<usize>
    where
        F: Fn(usize) -> &'static str,
        E: Fn(usize) -> bool,
    {
        self.handle_char_with(
            &AsciiPrefixMatcher,
            ch,
            now_ms,
            current,
            item_count,
            label_at,
            is_enabled,
        )
    }

    /// Feeds a typed character and returns the new highlighted index (if any)
    /// using a custom `matcher`.
    #[allow(clippy::too_many_arguments)]
    pub fn handle_char_with<M, F, E>(
        &mut self,
        matcher: &M,
        ch: char,
        now_ms: u64,
        current: Option<usize>,
        item_count: usize,
        label_at: F,
        is_enabled: E,
    ) -> Option<usize>
    where
        M: TypeaheadMatcher,
        F: Fn(usize) -> &'static str,
        E: Fn(usize) -> bool,
    {
        self.push_char(ch, now_ms);
        self.find_next_with(matcher, current, item_count, label_at, is_enabled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ITEMS: &[(&str, bool)] = &[
        ("Apple", true),
        ("Apricot", false), // disabled
        ("Avocado", true),
        ("Banana", true),
        ("Blueberry", true),
        ("Cherry", true),
        ("中文选项", true),
        ("中文设置", false), // disabled
        ("设置选项", true),
    ];

    fn label_at(i: usize) -> &'static str {
        ITEMS[i].0
    }

    fn is_enabled(i: usize) -> bool {
        ITEMS[i].1
    }

    #[test]
    fn prefix_match_and_row_count_unchanged() {
        let mut ta: Typeahead = Typeahead::new(500);
        let before_len = ITEMS.len();
        let idx = ta.handle_char('b', 100, Some(0), ITEMS.len(), label_at, is_enabled);
        assert_eq!(idx, Some(3));
        assert_eq!(ITEMS.len(), before_len);

        let idx = ta.handle_char('l', 200, idx, ITEMS.len(), label_at, is_enabled);
        assert_eq!(idx, Some(4));
        assert_eq!(ta.as_str(), "bl");
        assert_eq!(ITEMS.len(), before_len);
    }

    #[test]
    fn no_match_returns_none() {
        let mut ta: Typeahead = Typeahead::new(500);
        let idx = ta.handle_char('z', 100, Some(0), ITEMS.len(), label_at, is_enabled);
        assert_eq!(idx, None);
    }

    #[test]
    fn timeout_resets_prefix() {
        let mut ta: Typeahead = Typeahead::new(500);
        let idx = ta.handle_char('b', 100, Some(0), ITEMS.len(), label_at, is_enabled);
        assert_eq!(idx, Some(3));
        // After timeout (100 + 500 = 600), typing 'c' starts fresh instead of "bc".
        let idx = ta.handle_char('c', 600, idx, ITEMS.len(), label_at, is_enabled);
        assert_eq!(ta.as_str(), "c");
        assert_eq!(idx, Some(5));
    }

    #[test]
    fn repeated_first_char_cycles_skipping_disabled() {
        let mut ta: Typeahead = Typeahead::new(500);
        let idx = ta.handle_char('a', 100, Some(0), ITEMS.len(), label_at, is_enabled);
        assert_eq!(idx, Some(0)); // Apple
        // Second 'a' cycles past disabled Apricot (1) to Avocado (2).
        let idx = ta.handle_char('a', 200, idx, ITEMS.len(), label_at, is_enabled);
        assert_eq!(idx, Some(2)); // Avocado
        // Third 'a' wraps back to Apple (0).
        let idx = ta.handle_char('a', 300, idx, ITEMS.len(), label_at, is_enabled);
        assert_eq!(idx, Some(0)); // Apple
    }

    #[test]
    fn multibyte_utf8_input_and_buffer_boundary() {
        let mut ta: Typeahead<6> = Typeahead::new(500);
        // '中' is 3 bytes.
        assert!(ta.push_char('中', 100));
        assert_eq!(ta.len(), 3);
        let idx = ta.find_next(Some(0), ITEMS.len(), label_at, is_enabled);
        assert_eq!(idx, Some(6)); // 中文选项

        // '设' is 3 bytes -> fits exactly (6 bytes total).
        assert!(ta.push_char('设', 200));
        assert_eq!(ta.len(), 6);
        assert_eq!(ta.as_str(), "中设");

        // Adding another char does not overflow or split UTF-8.
        assert!(!ta.push_char('置', 250));
        assert_eq!(ta.as_str(), "中设");
    }

    #[test]
    fn repeated_multibyte_char_skips_disabled() {
        let mut ta: Typeahead = Typeahead::new(500);
        let idx = ta.handle_char('中', 100, Some(0), ITEMS.len(), label_at, is_enabled);
        assert_eq!(idx, Some(6)); // 中文选项
        // Second '中' skips disabled 中文设置 (7) and wraps to 中文选项 (6).
        let idx = ta.handle_char('中', 200, idx, ITEMS.len(), label_at, is_enabled);
        assert_eq!(idx, Some(6));
    }

    #[test]
    fn custom_matcher_supported() {
        struct ContainsMatcher;
        impl TypeaheadMatcher for ContainsMatcher {
            fn matches(&self, query: &str, label: &str) -> bool {
                label.contains(query)
            }
        }

        let mut ta: Typeahead = Typeahead::new(500);
        let idx = ta.handle_char_with(
            &ContainsMatcher,
            '文',
            100,
            Some(0),
            ITEMS.len(),
            label_at,
            is_enabled,
        );
        assert_eq!(idx, Some(6));
    }
}
