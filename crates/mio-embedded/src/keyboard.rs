//! Switchable soft keyboard layered on top of a static button matrix.
//!
//! Business code owns only committed field values (`FixedText<N>`) and target IDs; the keyboard
//! itself keeps its private draft buffer internally so callers never manage keyboard scratch space.

use crate::text::FixedText;

/// Available keyboard keymap faces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum KeyboardLayout {
    #[default]
    Numeric,
    AlphaLower,
    AlphaUpper,
    Symbol,
}

impl KeyboardLayout {
    /// Human-readable short label for status bars or mode buttons.
    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Numeric => "123",
            Self::AlphaLower => "abc",
            Self::AlphaUpper => "ABC",
            Self::Symbol => "#+=",
        }
    }

    /// Returns the static button-matrix key definitions for this layout.
    #[inline]
    pub const fn keys(self) -> &'static [KeyCap] {
        match self {
            Self::Numeric => NUMERIC_KEYS,
            Self::AlphaLower => ALPHA_LOWER_KEYS,
            Self::AlphaUpper => ALPHA_UPPER_KEYS,
            Self::Symbol => SYMBOL_KEYS,
        }
    }
}

/// Semantic action performed when a matrix button is activated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum KeyAction {
    /// Appends a character to the active draft buffer.
    Char(char),
    /// Deletes the last UTF-8 character from the active draft buffer.
    Backspace,
    /// Commits the active draft buffer to the bound target and detaches it.
    Confirm,
    /// Discards the active draft buffer without modifying the target and detaches it.
    Cancel,
    /// Switches the active keymap face while keeping the current target and draft.
    SwitchLayout(KeyboardLayout),
}

/// Single key descriptor in the keyboard button matrix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyCap {
    pub label: &'static str,
    pub action: KeyAction,
    /// Relative horizontal span in matrix grid units (1 for standard keys).
    pub width_units: u8,
}

/// Result produced by dispatching a key action through [`SoftKeyboard`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum KeyEventOutcome {
    /// No active target is bound (or the target was detached/destroyed).
    Ignored,
    /// Appended the character to the internal draft buffer.
    Appended(char),
    /// Rejected because the internal draft buffer reached capacity `N`.
    BufferFull,
    /// Removed the trailing character from the internal draft buffer.
    Backspaced,
    /// Backspace was pressed while the internal draft buffer was already empty.
    BackspaceEmpty,
    /// Switched the active keymap face; target binding and draft were preserved.
    LayoutSwitched(KeyboardLayout),
    /// Committed the internal draft into the caller's target buffer and unbound the target.
    Committed,
    /// Discarded the internal draft without changing the caller's target buffer and unbound it.
    Cancelled,
}

const fn key(label: &'static str, ch: char) -> KeyCap {
    KeyCap {
        label,
        action: KeyAction::Char(ch),
        width_units: 1,
    }
}

const fn ctrl(label: &'static str, action: KeyAction, width_units: u8) -> KeyCap {
    KeyCap {
        label,
        action,
        width_units,
    }
}

const NUMERIC_KEYS: &[KeyCap] = &[
    key("1", '1'),
    key("2", '2'),
    key("3", '3'),
    ctrl("BS", KeyAction::Backspace, 1),
    key("4", '4'),
    key("5", '5'),
    key("6", '6'),
    key(".", '.'),
    key("7", '7'),
    key("8", '8'),
    key("9", '9'),
    key("-", '-'),
    ctrl("abc", KeyAction::SwitchLayout(KeyboardLayout::AlphaLower), 1),
    key("0", '0'),
    ctrl("ESC", KeyAction::Cancel, 1),
    ctrl("OK", KeyAction::Confirm, 1),
];

const ALPHA_LOWER_KEYS: &[KeyCap] = &[
    key("q", 'q'),
    key("w", 'w'),
    key("e", 'e'),
    key("r", 'r'),
    key("t", 't'),
    key("y", 'y'),
    key("u", 'u'),
    key("i", 'i'),
    key("o", 'o'),
    key("p", 'p'),
    key("a", 'a'),
    key("s", 's'),
    key("d", 'd'),
    key("f", 'f'),
    key("g", 'g'),
    key("h", 'h'),
    key("j", 'j'),
    key("k", 'k'),
    key("l", 'l'),
    key("z", 'z'),
    key("x", 'x'),
    key("c", 'c'),
    key("v", 'v'),
    key("b", 'b'),
    key("n", 'n'),
    key("m", 'm'),
    ctrl("ABC", KeyAction::SwitchLayout(KeyboardLayout::AlphaUpper), 1),
    ctrl("123", KeyAction::SwitchLayout(KeyboardLayout::Numeric), 1),
    ctrl("#+=", KeyAction::SwitchLayout(KeyboardLayout::Symbol), 1),
    ctrl("SPC", KeyAction::Char(' '), 2),
    ctrl("BS", KeyAction::Backspace, 1),
    ctrl("ESC", KeyAction::Cancel, 1),
    ctrl("OK", KeyAction::Confirm, 2),
];

const ALPHA_UPPER_KEYS: &[KeyCap] = &[
    key("Q", 'Q'),
    key("W", 'W'),
    key("E", 'E'),
    key("R", 'R'),
    key("T", 'T'),
    key("Y", 'Y'),
    key("U", 'U'),
    key("I", 'I'),
    key("O", 'O'),
    key("P", 'P'),
    key("A", 'A'),
    key("S", 'S'),
    key("D", 'D'),
    key("F", 'F'),
    key("G", 'G'),
    key("H", 'H'),
    key("J", 'J'),
    key("K", 'K'),
    key("L", 'L'),
    key("Z", 'Z'),
    key("X", 'X'),
    key("C", 'C'),
    key("V", 'V'),
    key("B", 'B'),
    key("N", 'N'),
    key("M", 'M'),
    ctrl("abc", KeyAction::SwitchLayout(KeyboardLayout::AlphaLower), 1),
    ctrl("123", KeyAction::SwitchLayout(KeyboardLayout::Numeric), 1),
    ctrl("#+=", KeyAction::SwitchLayout(KeyboardLayout::Symbol), 1),
    ctrl("SPC", KeyAction::Char(' '), 2),
    ctrl("BS", KeyAction::Backspace, 1),
    ctrl("ESC", KeyAction::Cancel, 1),
    ctrl("OK", KeyAction::Confirm, 2),
];

const SYMBOL_KEYS: &[KeyCap] = &[
    key("!", '!'),
    key("@", '@'),
    key("#", '#'),
    key("$", '$'),
    key("%", '%'),
    key("^", '^'),
    key("&", '&'),
    key("*", '*'),
    key("(", '('),
    key(")", ')'),
    key("-", '-'),
    key("_", '_'),
    key("+", '+'),
    key("=", '='),
    key(":", ':'),
    key(";", ';'),
    key(",", ','),
    key(".", '.'),
    key("/", '/'),
    key("?", '?'),
    ctrl("123", KeyAction::SwitchLayout(KeyboardLayout::Numeric), 1),
    ctrl("abc", KeyAction::SwitchLayout(KeyboardLayout::AlphaLower), 1),
    ctrl("SPC", KeyAction::Char(' '), 2),
    ctrl("BS", KeyAction::Backspace, 1),
    ctrl("ESC", KeyAction::Cancel, 1),
    ctrl("OK", KeyAction::Confirm, 2),
];

/// Reusable soft keyboard with an internal fixed-capacity draft buffer.
#[derive(Debug, Clone)]
pub struct SoftKeyboard<const N: usize> {
    layout: KeyboardLayout,
    active_target: Option<u32>,
    draft: FixedText<N>,
}

impl<const N: usize> Default for SoftKeyboard<N> {
    fn default() -> Self {
        Self::new(KeyboardLayout::Numeric)
    }
}

impl<const N: usize> SoftKeyboard<N> {
    /// Creates a new unbound keyboard starting on `initial_layout`.
    #[inline]
    pub const fn new(initial_layout: KeyboardLayout) -> Self {
        Self {
            layout: initial_layout,
            active_target: None,
            draft: FixedText::new(),
        }
    }

    /// Returns the currently active keymap face.
    #[inline]
    pub const fn layout(&self) -> KeyboardLayout {
        self.layout
    }

    /// Returns the static button matrix keys for the active layout.
    #[inline]
    pub const fn keys(&self) -> &'static [KeyCap] {
        self.layout.keys()
    }

    /// Returns the currently bound target ID, if any.
    #[inline]
    pub const fn active_target(&self) -> Option<u32> {
        self.active_target
    }

    /// Read-only view of the keyboard's internal draft text for preview rendering.
    #[inline]
    pub fn draft_str(&self) -> &str {
        self.draft.as_str()
    }

    /// Switches the active keymap face without disturbing the active target or draft.
    #[inline]
    pub fn set_layout(&mut self, layout: KeyboardLayout) {
        self.layout = layout;
    }

    /// Binds the keyboard to `target_id` and seeds its internal draft from `initial_value`.
    ///
    /// If another target was previously bound, its uncommitted draft is discarded immediately so
    /// the old target receives no further keystrokes.
    pub fn bind_target(&mut self, target_id: u32, initial_value: &str) {
        self.active_target = Some(target_id);
        self.draft.clear();
        self.draft.push_str(initial_value);
    }

    /// Notifies the keyboard that a focused target has been destroyed.
    ///
    /// If `target_id` is currently bound, the keyboard clears its internal draft and detaches so
    /// subsequent key presses are ignored.
    pub fn on_target_destroyed(&mut self, target_id: u32) {
        if self.active_target == Some(target_id) {
            self.active_target = None;
            self.draft.clear();
        }
    }

    /// Explicitly cancels editing and discards the internal draft.
    pub fn cancel(&mut self) -> KeyEventOutcome {
        if self.active_target.is_none() {
            return KeyEventOutcome::Ignored;
        }
        self.active_target = None;
        self.draft.clear();
        KeyEventOutcome::Cancelled
    }

    /// Dispatches a matrix key by index in the current layout for `target_id`.
    ///
    /// Returns [`KeyEventOutcome::Ignored`] if `key_index` is out of bounds or if `target_id` is
    /// not the currently active target.
    pub fn press_key_for(
        &mut self,
        key_index: usize,
        target_id: u32,
        committed: &mut FixedText<N>,
    ) -> KeyEventOutcome {
        let Some(cap) = self.layout.keys().get(key_index) else {
            return KeyEventOutcome::Ignored;
        };
        self.handle_action_for(cap.action, target_id, committed)
    }

    /// Dispatches a [`KeyAction`] against `target_id`.
    ///
    /// Layout switches always succeed while a target is bound; editing actions only affect the
    /// keyboard's internal draft until [`KeyAction::Confirm`] copies the draft into `committed`.
    pub fn handle_action_for(
        &mut self,
        action: KeyAction,
        target_id: u32,
        committed: &mut FixedText<N>,
    ) -> KeyEventOutcome {
        if self.active_target != Some(target_id) {
            return KeyEventOutcome::Ignored;
        }

        match action {
            KeyAction::SwitchLayout(layout) => {
                self.layout = layout;
                KeyEventOutcome::LayoutSwitched(layout)
            }
            KeyAction::Char(ch) => {
                let mut tmp = [0u8; 4];
                let encoded = ch.encode_utf8(&mut tmp);
                if self.draft.len().saturating_add(encoded.len()) > N {
                    return KeyEventOutcome::BufferFull;
                }
                self.draft.push_char(ch);
                KeyEventOutcome::Appended(ch)
            }
            KeyAction::Backspace => {
                if self.pop_last_char() {
                    KeyEventOutcome::Backspaced
                } else {
                    KeyEventOutcome::BackspaceEmpty
                }
            }
            KeyAction::Confirm => {
                committed.clear();
                committed.push_str(self.draft.as_str());
                self.draft.clear();
                self.active_target = None;
                KeyEventOutcome::Committed
            }
            KeyAction::Cancel => {
                self.draft.clear();
                self.active_target = None;
                KeyEventOutcome::Cancelled
            }
        }
    }

    fn pop_last_char(&mut self) -> bool {
        let s = self.draft.as_str();
        let Some((idx, _)) = s.char_indices().next_back() else {
            return false;
        };
        let keep_len = idx;
        let mut truncated = FixedText::<N>::new();
        truncated.push_str(&s[..keep_len]);
        self.draft = truncated;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find_key(kb: &SoftKeyboard<16>, target: KeyAction) -> usize {
        kb.keys()
            .iter()
            .position(|k| k.action == target)
            .expect("key must exist in active layout")
    }

    #[test]
    fn switch_targets_and_layouts_old_target_gets_no_keys() {
        let mut kb = SoftKeyboard::<16>::new(KeyboardLayout::Numeric);
        let mut port = FixedText::<16>::new();
        port.push_str("80");
        let mut host = FixedText::<16>::new();
        host.push_str("ap");

        // Edit first target (port)
        kb.bind_target(1, port.as_str());
        let k8 = find_key(&kb, KeyAction::Char('8'));
        assert_eq!(kb.press_key_for(k8, 1, &mut port), KeyEventOutcome::Appended('8'));
        assert_eq!(kb.draft_str(), "808");

        // Switch directly to second target (host) without confirming port
        kb.bind_target(2, host.as_str());
        assert_eq!(kb.active_target(), Some(2));
        assert_eq!(kb.draft_str(), "ap");
        // Committed port remains untouched
        assert_eq!(port.as_str(), "80");

        // Old target (1) must ignore subsequent keys
        assert_eq!(kb.press_key_for(k8, 1, &mut port), KeyEventOutcome::Ignored);
        assert_eq!(port.as_str(), "80");
        assert_eq!(kb.draft_str(), "ap");

        // Switch layout from Numeric -> AlphaLower -> Symbol on target 2
        let to_alpha = find_key(&kb, KeyAction::SwitchLayout(KeyboardLayout::AlphaLower));
        assert_eq!(
            kb.press_key_for(to_alpha, 2, &mut host),
            KeyEventOutcome::LayoutSwitched(KeyboardLayout::AlphaLower)
        );
        let kp = find_key(&kb, KeyAction::Char('p'));
        assert_eq!(kb.press_key_for(kp, 2, &mut host), KeyEventOutcome::Appended('p'));

        let to_sym = find_key(&kb, KeyAction::SwitchLayout(KeyboardLayout::Symbol));
        assert_eq!(
            kb.press_key_for(to_sym, 2, &mut host),
            KeyEventOutcome::LayoutSwitched(KeyboardLayout::Symbol)
        );
        let kdash = find_key(&kb, KeyAction::Char('-'));
        assert_eq!(kb.press_key_for(kdash, 2, &mut host), KeyEventOutcome::Appended('-'));

        let ok = find_key(&kb, KeyAction::Confirm);
        assert_eq!(kb.press_key_for(ok, 2, &mut host), KeyEventOutcome::Committed);
        assert_eq!(host.as_str(), "app-");
        assert_eq!(kb.active_target(), None);
        assert_eq!(kb.draft_str(), "");
    }

    #[test]
    fn capacity_exhaustion_preserves_draft_and_committed() {
        let mut kb = SoftKeyboard::<4>::new(KeyboardLayout::Numeric);
        let mut pin = FixedText::<4>::new();
        pin.push_str("12");

        kb.bind_target(7, pin.as_str());
        assert_eq!(
            kb.handle_action_for(KeyAction::Char('3'), 7, &mut pin),
            KeyEventOutcome::Appended('3')
        );
        assert_eq!(
            kb.handle_action_for(KeyAction::Char('4'), 7, &mut pin),
            KeyEventOutcome::Appended('4')
        );
        assert_eq!(
            kb.handle_action_for(KeyAction::Char('5'), 7, &mut pin),
            KeyEventOutcome::BufferFull
        );
        assert_eq!(kb.draft_str(), "1234");
        assert_eq!(pin.as_str(), "12");

        // Backspace frees capacity cleanly
        assert_eq!(
            kb.handle_action_for(KeyAction::Backspace, 7, &mut pin),
            KeyEventOutcome::Backspaced
        );
        assert_eq!(
            kb.handle_action_for(KeyAction::Char('9'), 7, &mut pin),
            KeyEventOutcome::Appended('9')
        );
        assert_eq!(
            kb.handle_action_for(KeyAction::Confirm, 7, &mut pin),
            KeyEventOutcome::Committed
        );
        assert_eq!(pin.as_str(), "1239");
    }

    #[test]
    fn cancel_and_focus_destroy_discard_draft_without_mutating_committed() {
        let mut kb = SoftKeyboard::<16>::new(KeyboardLayout::AlphaLower);
        let mut name = FixedText::<16>::new();
        name.push_str("mio");

        // Cancel flow
        kb.bind_target(10, name.as_str());
        assert_eq!(
            kb.handle_action_for(KeyAction::Char('x'), 10, &mut name),
            KeyEventOutcome::Appended('x')
        );
        assert_eq!(
            kb.handle_action_for(KeyAction::Cancel, 10, &mut name),
            KeyEventOutcome::Cancelled
        );
        assert_eq!(name.as_str(), "mio");
        assert_eq!(kb.draft_str(), "");
        assert_eq!(kb.active_target(), None);

        // Focus destroyed flow
        kb.bind_target(11, name.as_str());
        assert_eq!(
            kb.handle_action_for(KeyAction::Char('z'), 11, &mut name),
            KeyEventOutcome::Appended('z')
        );
        kb.on_target_destroyed(11);
        assert_eq!(kb.active_target(), None);
        assert_eq!(kb.draft_str(), "");
        assert_eq!(
            kb.handle_action_for(KeyAction::Confirm, 11, &mut name),
            KeyEventOutcome::Ignored
        );
        assert_eq!(name.as_str(), "mio");
    }
}
