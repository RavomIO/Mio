//! Zero-allocation combobox state separating filter draft from committed selection.
//!
//! Typing into the fixed-capacity query buffer only narrows the filtered candidate set
//! via a caller-supplied predicate; it never overwrites [`ComboboxDraft::committed_key`].
//! Clear and cancel reset the draft without mutating the committed business value, and
//! confirm only accepts an enabled candidate from the *current* filtered set.

use crate::FixedText;

/// A single option presented to a [`ComboboxDraft`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ComboOption<'a> {
    /// Stable business key for this option.
    pub key: u32,
    /// Display label.
    pub label: &'a str,
    /// Disabled options remain visible if matched but cannot be confirmed.
    pub disabled: bool,
}

impl<'a> ComboOption<'a> {
    /// Creates an enabled option.
    #[inline]
    pub const fn new(key: u32, label: &'a str) -> Self {
        Self {
            key,
            label,
            disabled: false,
        }
    }

    /// Creates a disabled option.
    #[inline]
    pub const fn disabled(key: u32, label: &'a str) -> Self {
        Self {
            key,
            label,
            disabled: true,
        }
    }
}

/// Outcome of attempting to confirm a candidate in [`ComboboxDraft`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ComboCommit {
    /// Committed a matching enabled option key.
    Committed(u32),
    /// No matching candidate was available for the current query.
    NoMatch,
    /// The targeted candidate is disabled and cannot be selected.
    Disabled,
}

/// Fixed-capacity combobox state that keeps the filter query draft separate from
/// the committed business selection key.
#[derive(Clone, Copy)]
pub struct ComboboxDraft<const N: usize> {
    committed_key: Option<u32>,
    query: FixedText<N>,
    query_dirty: bool,
    open: bool,
    active_candidate: Option<usize>,
}

impl<const N: usize> Default for ComboboxDraft<N> {
    fn default() -> Self {
        Self::new(None)
    }
}

impl<const N: usize> ComboboxDraft<N> {
    /// Creates a new combobox draft with an optional initial committed key.
    #[inline]
    pub const fn new(initial_key: Option<u32>) -> Self {
        Self {
            committed_key: initial_key,
            query: FixedText::new(),
            query_dirty: false,
            open: false,
            active_candidate: None,
        }
    }

    /// Returns the currently committed business key.
    #[inline]
    pub const fn committed_key(&self) -> Option<u32> {
        self.committed_key
    }

    /// Returns the current filter query draft.
    #[inline]
    pub fn query(&self) -> &str {
        self.query.as_str()
    }

    /// Returns whether the candidate popup is currently open.
    #[inline]
    pub const fn is_open(&self) -> bool {
        self.open
    }

    /// Returns whether the user has modified the query draft since the last clear, cancel, or commit.
    #[inline]
    pub const fn is_query_dirty(&self) -> bool {
        self.query_dirty
    }

    /// Returns the highlighted index within the *filtered* candidate list, if any.
    #[inline]
    pub const fn active_candidate(&self) -> Option<usize> {
        self.active_candidate
    }

    /// Opens the candidate list without modifying the query or committed key.
    #[inline]
    pub fn open(&mut self) {
        self.open = true;
    }

    /// Replaces the filter query draft (truncating cleanly on UTF-8 boundaries).
    ///
    /// Opens the candidate list and clears any stale highlight without modifying
    /// [`Self::committed_key`].
    pub fn set_query(&mut self, text: &str) {
        self.query.clear();
        self.query.push_str(text);
        self.query_dirty = !self.query.is_empty();
        self.open = true;
        self.active_candidate = None;
    }

    /// Appends UTF-8 text (including CJK prefixes) to the filter query draft.
    ///
    /// Opens the candidate list and clears any stale highlight without modifying
    /// [`Self::committed_key`].
    pub fn append_query(&mut self, text: &str) {
        self.query.push_str(text);
        self.query_dirty = !self.query.is_empty();
        self.open = true;
        self.active_candidate = None;
    }

    /// Clears only the filter query draft and highlight; preserves [`Self::committed_key`].
    pub fn clear_query(&mut self) {
        self.query.clear();
        self.query_dirty = false;
        self.active_candidate = None;
    }

    /// Cancels the current editing session: discards the draft query, closes the list,
    /// and preserves [`Self::committed_key`].
    pub fn cancel(&mut self) {
        self.query.clear();
        self.query_dirty = false;
        self.open = false;
        self.active_candidate = None;
    }

    /// Moves the highlighted index within the currently filtered candidates.
    ///
    /// Never modifies [`Self::committed_key`]. Returns `None` if no candidates match.
    pub fn move_active<'a, F>(
        &mut self,
        delta: isize,
        options: &[ComboOption<'a>],
        mut filter: F,
    ) -> Option<usize>
    where
        F: FnMut(&ComboOption<'a>, &str) -> bool,
    {
        let q = self.query.as_str();
        let count = options.iter().filter(|opt| filter(opt, q)).count();
        if count == 0 {
            self.active_candidate = None;
            return None;
        }
        let next = match self.active_candidate {
            Some(cur) => {
                let shifted = (cur as isize).saturating_add(delta);
                shifted.clamp(0, (count - 1) as isize) as usize
            }
            None => {
                if delta < 0 {
                    count - 1
                } else {
                    0
                }
            }
        };
        self.active_candidate = Some(next);
        Some(next)
    }

    /// Confirms the highlighted candidate (or the first matching candidate if none is highlighted).
    ///
    /// Only enabled options from the *current* filtered set can be committed.
    pub fn confirm<'a, F>(&mut self, options: &[ComboOption<'a>], filter: F) -> ComboCommit
    where
        F: FnMut(&ComboOption<'a>, &str) -> bool,
    {
        let target = self.active_candidate.unwrap_or(0);
        self.confirm_at(target, options, filter)
    }

    /// Confirms the candidate at `candidate_index` within the *current* filtered set.
    ///
    /// If the index is out of bounds or the option is disabled, [`Self::committed_key`]
    /// remains unchanged.
    pub fn confirm_at<'a, F>(
        &mut self,
        candidate_index: usize,
        options: &[ComboOption<'a>],
        mut filter: F,
    ) -> ComboCommit
    where
        F: FnMut(&ComboOption<'a>, &str) -> bool,
    {
        let q = self.query.as_str();
        let Some(opt) = options
            .iter()
            .filter(|opt| filter(opt, q))
            .nth(candidate_index)
        else {
            return ComboCommit::NoMatch;
        };
        if opt.disabled {
            return ComboCommit::Disabled;
        }
        self.commit_key_inner(opt.key)
    }

    /// Confirms the option with stable `key` only if it matches the *current* filter
    /// and is enabled.
    pub fn confirm_key<'a, F>(
        &mut self,
        key: u32,
        options: &[ComboOption<'a>],
        mut filter: F,
    ) -> ComboCommit
    where
        F: FnMut(&ComboOption<'a>, &str) -> bool,
    {
        let q = self.query.as_str();
        let Some(opt) = options
            .iter()
            .filter(|opt| filter(opt, q))
            .find(|opt| opt.key == key)
        else {
            return ComboCommit::NoMatch;
        };
        if opt.disabled {
            return ComboCommit::Disabled;
        }
        self.commit_key_inner(opt.key)
    }

    fn commit_key_inner(&mut self, key: u32) -> ComboCommit {
        self.committed_key = Some(key);
        self.query.clear();
        self.query_dirty = false;
        self.open = false;
        self.active_candidate = None;
        ComboCommit::Committed(key)
    }
}
