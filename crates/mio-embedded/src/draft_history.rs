//! Bounded, zero-heap undo/redo history for in-app settings drafts.
//!
//! Stores fixed-capacity field deltas so consecutive edits within the same
//! interaction boundary (such as a slider drag or repeated keystrokes) coalesce
//! into a single undo step. Replaying undo/redo only returns deltas for the
//! caller's in-memory draft and never emits device writes automatically.

/// Single field transition stored in [`DraftHistory`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DraftDelta<K, V> {
    pub field: K,
    pub before: V,
    pub after: V,
}

/// Fixed-capacity ring buffer tracking undo and redo deltas for a draft.
///
/// The oldest undo entry is evicted when capacity `N` is reached. Starting a
/// new edit while redo entries exist discards the redo branch.
#[derive(Debug, Clone)]
pub struct DraftHistory<K, V, const N: usize> {
    entries: [Option<DraftDelta<K, V>>; N],
    start: usize,
    len: usize,
    cursor: usize,
    active_group: Option<u32>,
}

impl<K: Copy + PartialEq, V: Copy + PartialEq, const N: usize> Default for DraftHistory<K, V, N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Copy + PartialEq, V: Copy + PartialEq, const N: usize> DraftHistory<K, V, N> {
    /// Creates an empty draft history with capacity `N`.
    #[inline]
    pub const fn new() -> Self {
        Self {
            entries: [None; N],
            start: 0,
            len: 0,
            cursor: 0,
            active_group: None,
        }
    }

    /// Maximum number of undo + redo steps retained.
    #[inline]
    pub const fn capacity(&self) -> usize {
        N
    }

    /// Total number of retained steps (undo + redo).
    #[inline]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when there are no undo or redo steps.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Number of steps available to undo.
    #[inline]
    pub const fn undo_len(&self) -> usize {
        self.cursor
    }

    /// Number of steps available to redo.
    #[inline]
    pub const fn redo_len(&self) -> usize {
        self.len - self.cursor
    }

    /// Returns `true` if at least one step can be undone.
    #[inline]
    pub const fn can_undo(&self) -> bool {
        self.cursor > 0
    }

    /// Returns `true` if at least one step can be redone.
    #[inline]
    pub const fn can_redo(&self) -> bool {
        self.cursor < self.len
    }

    /// Ends the current coalescing group so the next edit starts a new step.
    #[inline]
    pub fn end_group(&mut self) {
        self.active_group = None;
    }

    /// Records a standalone edit as its own undo step.
    #[inline]
    pub fn record(&mut self, field: K, before: V, after: V) -> bool {
        self.record_in_group(field, before, after, None)
    }

    /// Records an edit associated with an optional interaction `group`.
    ///
    /// Consecutive edits sharing the same `Some(group)` and `field` coalesce
    /// into a single step. If the coalesced `after` returns to the original
    /// `before`, the step is removed so no-op drags do not pollute history.
    pub fn record_in_group(
        &mut self,
        field: K,
        before: V,
        after: V,
        group: Option<u32>,
    ) -> bool {
        if N == 0 || before == after {
            return false;
        }

        // Coalesce with the top undo entry if it belongs to the same active group and field.
        if let Some(g) = group
            && self.active_group == Some(g)
            && self.cursor > 0
        {
            let top_idx = (self.start + self.cursor - 1) % N;
            if let Some(mut top) = self.entries[top_idx]
                && top.field == field
            {
                self.len = self.cursor;
                if top.before == after {
                    // Dragged back to the starting value: drop the net no-op step.
                    self.entries[top_idx] = None;
                    self.len -= 1;
                    self.cursor -= 1;
                    self.active_group = None;
                } else {
                    top.after = after;
                    self.entries[top_idx] = Some(top);
                }
                return true;
            }
        }

        // Discard any redo branch before pushing a new edit.
        for i in self.cursor..self.len {
            let idx = (self.start + i) % N;
            self.entries[idx] = None;
        }
        self.len = self.cursor;

        // Evict the oldest undo entry when at capacity.
        if self.len == N {
            self.entries[self.start] = None;
            self.start = (self.start + 1) % N;
            self.len -= 1;
            self.cursor -= 1;
        }

        let write_idx = (self.start + self.len) % N;
        self.entries[write_idx] = Some(DraftDelta {
            field,
            before,
            after,
        });
        self.len += 1;
        self.cursor += 1;
        self.active_group = group;
        true
    }

    /// Steps backward by one delta and returns it for the caller to apply `before`.
    ///
    /// Does not perform any device I/O.
    pub fn undo(&mut self) -> Option<DraftDelta<K, V>> {
        self.active_group = None;
        if self.cursor == 0 {
            return None;
        }
        self.cursor -= 1;
        let idx = (self.start + self.cursor) % N;
        self.entries[idx]
    }

    /// Steps forward by one delta and returns it for the caller to apply `after`.
    ///
    /// Does not perform any device I/O.
    pub fn redo(&mut self) -> Option<DraftDelta<K, V>> {
        self.active_group = None;
        if self.cursor == self.len {
            return None;
        }
        let idx = (self.start + self.cursor) % N;
        self.cursor += 1;
        self.entries[idx]
    }

    /// Discards all undo and redo entries (e.g., when cancelling a draft).
    pub fn clear(&mut self) {
        self.entries = [None; N];
        self.start = 0;
        self.len = 0;
        self.cursor = 0;
        self.active_group = None;
    }

    /// Marks the current draft as saved/sent to the device.
    ///
    /// Clears history so commands already transmitted to the device are never
    /// automatically undone.
    #[inline]
    pub fn mark_saved(&mut self) {
        self.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Field {
        Brightness,
        Volume,
        Timeout,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct Draft {
        brightness: i32,
        volume: i32,
        timeout: i32,
    }

    impl Draft {
        fn apply_undo(&mut self, delta: DraftDelta<Field, i32>) {
            match delta.field {
                Field::Brightness => self.brightness = delta.before,
                Field::Volume => self.volume = delta.before,
                Field::Timeout => self.timeout = delta.before,
            }
        }

        fn apply_redo(&mut self, delta: DraftDelta<Field, i32>) {
            match delta.field {
                Field::Brightness => self.brightness = delta.after,
                Field::Volume => self.volume = delta.after,
                Field::Timeout => self.timeout = delta.after,
            }
        }
    }

    #[test]
    fn slider_drag_coalesces_into_one_undo_step() {
        let mut draft = Draft {
            brightness: 20,
            volume: 50,
            timeout: 30,
        };
        let mut hist = DraftHistory::<Field, i32, 8>::new();

        // Simulate a single slider drag (group = Some(1)).
        for next in [25, 35, 50, 75, 80] {
            hist.record_in_group(Field::Brightness, draft.brightness, next, Some(1));
            draft.brightness = next;
        }
        hist.end_group();

        assert_eq!(hist.undo_len(), 1);
        assert_eq!(hist.redo_len(), 0);
        assert_eq!(draft.brightness, 80);

        let d = hist.undo().unwrap();
        assert_eq!(d.before, 20);
        assert_eq!(d.after, 80);
        draft.apply_undo(d);
        assert_eq!(draft.brightness, 20);
        assert!(!hist.can_undo());
        assert!(hist.can_redo());

        let r = hist.redo().unwrap();
        draft.apply_redo(r);
        assert_eq!(draft.brightness, 80);
    }

    #[test]
    fn drag_back_to_origin_removes_noop_step() {
        let mut hist = DraftHistory::<Field, i32, 4>::new();
        hist.record_in_group(Field::Brightness, 50, 70, Some(1));
        hist.record_in_group(Field::Brightness, 70, 50, Some(1));
        assert!(hist.is_empty());
        assert!(!hist.can_undo());
    }

    #[test]
    fn new_edit_after_undo_clears_redo_branch() {
        let mut hist = DraftHistory::<Field, i32, 8>::new();
        hist.record(Field::Brightness, 10, 20);
        hist.record(Field::Brightness, 20, 30);
        hist.record(Field::Brightness, 30, 40);

        assert_eq!(hist.undo().unwrap().before, 30);
        assert_eq!(hist.undo().unwrap().before, 20);
        assert_eq!(hist.undo_len(), 1);
        assert_eq!(hist.redo_len(), 2);

        // New edit invalidates redo branch.
        hist.record(Field::Volume, 50, 60);
        assert_eq!(hist.undo_len(), 2);
        assert_eq!(hist.redo_len(), 0);
        assert!(!hist.can_redo());
        assert_eq!(hist.redo(), None);
    }

    #[test]
    fn cross_field_undo_and_redo() {
        let mut draft = Draft {
            brightness: 10,
            volume: 20,
            timeout: 30,
        };
        let mut hist = DraftHistory::<Field, i32, 8>::new();

        hist.record(Field::Brightness, 10, 40);
        draft.brightness = 40;
        hist.record(Field::Volume, 20, 60);
        draft.volume = 60;
        hist.record(Field::Timeout, 30, 90);
        draft.timeout = 90;

        draft.apply_undo(hist.undo().unwrap());
        draft.apply_undo(hist.undo().unwrap());
        draft.apply_undo(hist.undo().unwrap());
        assert_eq!(
            draft,
            Draft {
                brightness: 10,
                volume: 20,
                timeout: 30
            }
        );

        draft.apply_redo(hist.redo().unwrap());
        draft.apply_redo(hist.redo().unwrap());
        assert_eq!(
            draft,
            Draft {
                brightness: 40,
                volume: 60,
                timeout: 30
            }
        );
    }

    #[test]
    fn capacity_evicts_oldest_entry() {
        let mut hist = DraftHistory::<Field, i32, 3>::new();
        hist.record(Field::Brightness, 0, 1);
        hist.record(Field::Brightness, 1, 2);
        hist.record(Field::Brightness, 2, 3);
        hist.record(Field::Brightness, 3, 4);

        assert_eq!(hist.capacity(), 3);
        assert_eq!(hist.len(), 3);
        assert_eq!(hist.undo().unwrap().before, 3);
        assert_eq!(hist.undo().unwrap().before, 2);
        assert_eq!(hist.undo().unwrap().before, 1);
        assert_eq!(hist.undo(), None);
    }

    #[test]
    fn cancel_and_save_clear_history_without_device_writes() {
        let mut device_writes = 0usize;
        let baseline = Draft {
            brightness: 50,
            volume: 50,
            timeout: 30,
        };
        let mut draft = baseline;
        let mut hist = DraftHistory::<Field, i32, 8>::new();

        // Edit and undo/redo only affect the draft, never the device.
        hist.record(Field::Brightness, 50, 80);
        draft.brightness = 80;
        draft.apply_undo(hist.undo().unwrap());
        draft.apply_redo(hist.redo().unwrap());
        assert_eq!(device_writes, 0);

        // Cancel discards draft edits and clears history.
        draft = baseline;
        hist.clear();
        assert_eq!(draft, baseline);
        assert!(hist.is_empty());
        assert_eq!(device_writes, 0);

        // New edits, then explicit save writes to device and clears undo history.
        hist.record(Field::Volume, 50, 90);
        draft.volume = 90;
        device_writes += 1;
        hist.mark_saved();
        assert_eq!(draft.volume, 90);
        assert_eq!(device_writes, 1);
        assert!(!hist.can_undo());
        assert_eq!(hist.undo(), None);
    }
}
