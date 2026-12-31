//! Bounded, zero-heap draft state store for virtualized lists.
//!
//! Virtualized list rows recycle their render objects and bitmaps as they scroll
//! out of view, which would normally discard in-progress edits. [`DraftStore`]
//! keeps only rows with uncommitted drafts, indexed by a stable [`RowKey`]
//! rather than list position, within a compile-time bounded slot budget.
//!
//! When the budget is exhausted, insertion returns [`DraftError::BudgetFull`]
//! instead of silently evicting user input so the host can explicitly decide to
//! commit, discard, or reject switching to the new row.

use crate::text::FixedText;

/// Stable identifier for a logical row in a virtualized list.
///
/// Unlike a row index, a `RowKey` remains bound to the same logical item across
/// scrolling, insertion, deletion, and reordering.
pub type RowKey = u64;

/// Error returned when a draft cannot be retained inside the bounded store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum DraftError {
    /// All slots in the store are occupied by uncommitted drafts.
    ///
    /// The host must explicitly [`DraftStore::commit`], [`DraftStore::discard`],
    /// or reject switching to `key`.
    BudgetFull { key: RowKey },
}

/// Uncommitted edit state retained for a single virtual list row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DraftEntry<const TEXT_CAP: usize> {
    key: RowKey,
    text: FixedText<TEXT_CAP>,
    cursor: usize,
    dirty: bool,
}

impl<const TEXT_CAP: usize> DraftEntry<TEXT_CAP> {
    fn new(key: RowKey, text: &str, cursor: usize, dirty: bool) -> Self {
        let mut buf = FixedText::new();
        buf.push_str(text);
        let cursor = clamp_char_boundary(buf.as_str(), cursor);
        Self {
            key,
            text: buf,
            cursor,
            dirty,
        }
    }

    /// Stable row key owning this draft.
    #[inline]
    pub const fn key(&self) -> RowKey {
        self.key
    }

    /// Current uncommitted draft text.
    #[inline]
    pub fn text(&self) -> &str {
        self.text.as_str()
    }

    /// Current UTF-8 byte cursor position within [`Self::text`].
    #[inline]
    pub const fn cursor(&self) -> usize {
        self.cursor
    }

    /// Returns `true` when the entry holds uncommitted user edits.
    #[inline]
    pub const fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Replaces the draft text and cursor position, marking the entry dirty.
    pub fn set_text(&mut self, text: &str, cursor: usize) {
        self.text.clear();
        self.text.push_str(text);
        self.cursor = clamp_char_boundary(self.text.as_str(), cursor);
        self.dirty = true;
    }

    /// Updates the cursor position, clamped to a valid UTF-8 boundary.
    pub fn set_cursor(&mut self, cursor: usize) {
        self.cursor = clamp_char_boundary(self.text.as_str(), cursor);
    }

    /// Static memory footprint of this retained entry in bytes.
    #[inline]
    pub const fn byte_size(&self) -> usize {
        core::mem::size_of::<Self>()
    }

    /// Active UTF-8 byte length of the draft text.
    #[inline]
    pub const fn text_bytes(&self) -> usize {
        self.text.len()
    }
}

/// Fixed-capacity, zero-heap store for uncommitted virtual list row drafts.
pub struct DraftStore<const MAX_ENTRIES: usize, const TEXT_CAP: usize> {
    slots: [Option<DraftEntry<TEXT_CAP>>; MAX_ENTRIES],
}

impl<const MAX_ENTRIES: usize, const TEXT_CAP: usize> Default
    for DraftStore<MAX_ENTRIES, TEXT_CAP>
{
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_ENTRIES: usize, const TEXT_CAP: usize> DraftStore<MAX_ENTRIES, TEXT_CAP> {
    /// Creates an empty draft store with zero heap allocation.
    #[inline]
    pub const fn new() -> Self {
        Self {
            slots: [None; MAX_ENTRIES],
        }
    }

    /// Maximum number of retained drafts.
    #[inline]
    pub const fn capacity(&self) -> usize {
        MAX_ENTRIES
    }

    /// Number of currently retained drafts.
    pub fn len(&self) -> usize {
        self.slots.iter().filter(|s| s.is_some()).count()
    }

    /// Returns `true` if no drafts are retained.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns `true` when all draft slots are occupied.
    #[inline]
    pub fn is_full(&self) -> bool {
        self.len() >= MAX_ENTRIES
    }

    /// Looks up a retained draft by its stable row key.
    pub fn get(&self, key: RowKey) -> Option<&DraftEntry<TEXT_CAP>> {
        self.slots.iter().flatten().find(|e| e.key == key)
    }

    /// Looks up a mutable retained draft by its stable row key.
    pub fn get_mut(&mut self, key: RowKey) -> Option<&mut DraftEntry<TEXT_CAP>> {
        self.slots.iter_mut().flatten().find(|e| e.key == key)
    }

    /// Returns an existing draft for `key`, or allocates a new slot initialized
    /// from `initial` and `cursor`.
    ///
    /// Returns [`DraftError::BudgetFull`] without evicting any existing draft
    /// when no slot is available.
    pub fn begin_or_get(
        &mut self,
        key: RowKey,
        initial: &str,
        cursor: usize,
    ) -> Result<&mut DraftEntry<TEXT_CAP>, DraftError> {
        if let Some(idx) = self.slots.iter().position(|s| matches!(s, Some(e) if e.key == key)) {
            return Ok(self.slots[idx].as_mut().unwrap());
        }
        let free_idx = self
            .slots
            .iter()
            .position(Option::is_none)
            .ok_or(DraftError::BudgetFull { key })?;
        self.slots[free_idx] = Some(DraftEntry::new(key, initial, cursor, false));
        Ok(self.slots[free_idx].as_mut().unwrap())
    }

    /// Inserts or updates a dirty draft for `key`.
    ///
    /// Never silently drops existing drafts when capacity is reached.
    pub fn upsert(
        &mut self,
        key: RowKey,
        text: &str,
        cursor: usize,
    ) -> Result<(), DraftError> {
        let entry = self.begin_or_get(key, text, cursor)?;
        entry.set_text(text, cursor);
        Ok(())
    }

    /// Commits and removes the draft for `key`, returning it so the host can
    /// persist the value to its backing model.
    pub fn commit(&mut self, key: RowKey) -> Option<DraftEntry<TEXT_CAP>> {
        let idx = self.slots.iter().position(|s| matches!(s, Some(e) if e.key == key))?;
        self.slots[idx].take()
    }

    /// Explicitly discards and removes the draft for `key`.
    #[inline]
    pub fn discard(&mut self, key: RowKey) -> Option<DraftEntry<TEXT_CAP>> {
        self.commit(key)
    }

    /// Removes retained drafts whose stable keys are no longer present in `live_keys`.
    ///
    /// Remaining drafts stay bound to their original `RowKey` regardless of how
    /// `live_keys` is reordered. Returns the number of removed drafts.
    pub fn retain_keys(&mut self, live_keys: &[RowKey]) -> usize {
        let mut removed = 0;
        for slot in &mut self.slots {
            if let Some(entry) = slot
                && !live_keys.contains(&entry.key)
            {
                *slot = None;
                removed += 1;
            }
        }
        removed
    }

    /// Iterates over all currently retained draft entries.
    pub fn iter(&self) -> impl Iterator<Item = &DraftEntry<TEXT_CAP>> {
        self.slots.iter().flatten()
    }

    /// Iterates over `(key, byte_size)` for every retained entry.
    pub fn iter_sizes(&self) -> impl Iterator<Item = (RowKey, usize)> + '_ {
        self.iter().map(|e| (e.key(), e.byte_size()))
    }

    /// Total static bytes occupied by currently retained entries.
    pub fn retained_bytes(&self) -> usize {
        self.len() * core::mem::size_of::<DraftEntry<TEXT_CAP>>()
    }

    /// Total static bytes reserved by this store.
    #[inline]
    pub const fn total_budget_bytes(&self) -> usize {
        core::mem::size_of::<Self>()
    }
}

fn clamp_char_boundary(s: &str, mut idx: usize) -> usize {
    if idx >= s.len() {
        return s.len();
    }
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_draft_and_cursor_across_scroll_recycle() {
        let mut store: DraftStore<4, 32> = DraftStore::new();
        let row_key: RowKey = 42;

        // User starts editing row 42.
        store.upsert(row_key, "hello world", 5).unwrap();

        // Row scrolls out of view (render object dropped, store retains draft).
        let _ = store.get(row_key);

        // Row scrolls back in: begin_or_get returns retained draft & cursor,
        // ignoring the stale source value.
        let entry = store.begin_or_get(row_key, "stale", 0).unwrap();
        assert_eq!(entry.key(), row_key);
        assert_eq!(entry.text(), "hello world");
        assert_eq!(entry.cursor(), 5);
        assert!(entry.is_dirty());
    }

    #[test]
    fn delete_and_reorder_never_cross_bind_rows() {
        let mut store: DraftStore<4, 32> = DraftStore::new();
        store.upsert(10, "alpha", 2).unwrap();
        store.upsert(20, "beta", 4).unwrap();
        store.upsert(30, "gamma", 1).unwrap();

        // Reorder [30, 10] and delete 20.
        let removed = store.retain_keys(&[30, 10]);
        assert_eq!(removed, 1);
        assert_eq!(store.len(), 2);
        assert!(store.get(20).is_none());
        assert_eq!(store.get(10).unwrap().text(), "alpha");
        assert_eq!(store.get(10).unwrap().cursor(), 2);
        assert_eq!(store.get(30).unwrap().text(), "gamma");
        assert_eq!(store.get(30).unwrap().cursor(), 1);
    }

    #[test]
    fn budget_full_never_silently_drops_and_reports_sizes() {
        let mut store: DraftStore<2, 16> = DraftStore::new();
        store.upsert(1, "one", 3).unwrap();
        store.upsert(2, "two", 2).unwrap();
        assert!(store.is_full());

        // Attempting to open a third draft fails loudly without evicting 1 or 2.
        assert_eq!(
            store.upsert(3, "three", 5),
            Err(DraftError::BudgetFull { key: 3 })
        );
        assert_eq!(store.get(1).unwrap().text(), "one");
        assert_eq!(store.get(2).unwrap().text(), "two");
        assert!(store.get(3).is_none());

        // Every retained entry reports its exact byte size.
        let mut sizes = [(0u64, 0usize); 2];
        let mut count = 0;
        for (k, bytes) in store.iter_sizes() {
            sizes[count] = (k, bytes);
            assert_eq!(bytes, core::mem::size_of::<DraftEntry<16>>());
            count += 1;
        }
        assert_eq!(count, 2);
        assert_eq!(
            store.retained_bytes(),
            2 * core::mem::size_of::<DraftEntry<16>>()
        );
        assert!(store.total_budget_bytes() >= store.retained_bytes());

        // Host commits row 1 to free budget, then row 3 succeeds.
        let committed = store.commit(1).unwrap();
        assert_eq!(committed.text(), "one");
        store.upsert(3, "three", 5).unwrap();
        assert_eq!(store.get(3).unwrap().text(), "three");
        assert_eq!(store.get(3).unwrap().cursor(), 5);
    }

    #[test]
    fn cursor_clamps_to_utf8_boundary() {
        let mut store: DraftStore<2, 16> = DraftStore::new();
        store.upsert(7, "你好", 4).unwrap();
        assert_eq!(store.get(7).unwrap().cursor(), 3);
    }
}
