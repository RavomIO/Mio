//! Zero-heap, `#![no_std]` reorder session for pointer drag and rotary encoder lists.
//!
//! Tracks the lifted item by stable key, its original index, the current preview
//! candidate index, and pointer grab offset. Backing data is never mutated during
//! drag or encoder stepping; callers receive at most one [`ReorderMove`] on confirm.

/// Stable item identifier used to track a lifted item across layout updates.
pub type ReorderKey = u64;

/// Single committed move emitted when a reorder session is confirmed at a new slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ReorderMove {
    pub key: ReorderKey,
    pub from: usize,
    pub to: usize,
}

/// Active reorder state mirroring the lifted item, origin, candidate, and grab offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ReorderLift {
    pub key: ReorderKey,
    pub from: usize,
    pub to: usize,
    pub grab_offset: i32,
}

/// Stateful controller for drag-to-reorder and encoder-based list reordering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReorderSession {
    lift: Option<ReorderLift>,
}

impl ReorderSession {
    /// Creates an idle reorder session.
    #[inline]
    pub const fn new() -> Self {
        Self { lift: None }
    }

    /// Returns the currently lifted item state, if any.
    #[inline]
    pub const fn active(&self) -> Option<ReorderLift> {
        self.lift
    }

    /// Returns `true` while an item is lifted for drag or encoder reordering.
    #[inline]
    pub const fn is_active(&self) -> bool {
        self.lift.is_some()
    }

    /// Returns `true` when normal item clicks should be accepted.
    ///
    /// Immediately after [`Self::confirm`] or [`Self::cancel`], this returns `true`
    /// so the first click following a drop is never lost.
    #[inline]
    pub const fn can_click(&self) -> bool {
        self.lift.is_none()
    }

    /// Starts a reorder session for the item identified by `key` at index `from`.
    ///
    /// Returns `false` if `from >= len`.
    pub fn begin(&mut self, key: ReorderKey, from: usize, len: usize, grab_offset: i32) -> bool {
        if from >= len {
            return false;
        }
        self.lift = Some(ReorderLift {
            key,
            from,
            to: from,
            grab_offset,
        });
        true
    }

    /// Updates the preview candidate index for a pointer drag, clamped to `0..len`.
    ///
    /// Returns `true` if the candidate index changed.
    pub fn update_candidate(&mut self, target: usize, len: usize) -> bool {
        let Some(lift) = self.lift.as_mut() else {
            return false;
        };
        if len == 0 {
            self.lift = None;
            return true;
        }
        let clamped = target.min(len - 1);
        if lift.to == clamped {
            return false;
        }
        lift.to = clamped;
        true
    }

    /// Steps the preview candidate index by `delta` for rotary encoder / keyboard control.
    ///
    /// Returns `true` if the candidate index changed.
    pub fn move_by(&mut self, delta: i32, len: usize) -> bool {
        let Some(lift) = self.lift.as_ref() else {
            return false;
        };
        if len == 0 {
            self.lift = None;
            return true;
        }
        let max_idx = (len - 1) as i64;
        let next = (lift.to as i64 + delta as i64).clamp(0, max_idx) as usize;
        self.update_candidate(next, len)
    }

    /// Reconciles an active session with the current list of stable keys.
    ///
    /// If the lifted key was removed during the drag, the session is cancelled and
    /// this returns `true`. Otherwise `from` is synced to the key's current index
    /// and `to` is clamped to `0..keys.len()`.
    pub fn sync_keys(&mut self, keys: &[ReorderKey]) -> bool {
        let Some(lift) = self.lift.as_mut() else {
            return false;
        };
        let Some(current_idx) = keys.iter().position(|&k| k == lift.key) else {
            self.lift = None;
            return true;
        };
        lift.from = current_idx;
        lift.to = lift.to.min(keys.len().saturating_sub(1));
        false
    }

    /// Cancels the active reorder session without emitting a move.
    ///
    /// Returns `true` if a session was active.
    pub fn cancel(&mut self) -> bool {
        self.lift.take().is_some()
    }

    /// Confirms the active reorder session and immediately restores click handling.
    ///
    /// Returns `Some(ReorderMove)` exactly once if the item moved to a different index,
    /// or `None` if it was dropped back at its original index or no session was active.
    pub fn confirm(&mut self) -> Option<ReorderMove> {
        let lift = self.lift.take()?;
        if lift.from == lift.to {
            return None;
        }
        Some(ReorderMove {
            key: lift.key,
            from: lift.from,
            to: lift.to,
        })
    }

    /// Maps a visual preview slot index to the corresponding source index in the list.
    ///
    /// When idle, returns `display_idx` unchanged.
    pub fn preview_index(&self, display_idx: usize, len: usize) -> usize {
        let Some(lift) = self.lift else {
            return display_idx;
        };
        if display_idx >= len || lift.from >= len || lift.to >= len {
            return display_idx;
        }
        if lift.from == lift.to {
            return display_idx;
        }
        if display_idx == lift.to {
            lift.from
        } else if lift.from < lift.to {
            if display_idx >= lift.from && display_idx < lift.to {
                display_idx + 1
            } else {
                display_idx
            }
        } else if display_idx > lift.to && display_idx <= lift.from {
            display_idx - 1
        } else {
            display_idx
        }
    }
}

/// Applies a single committed [`ReorderMove`] to `items` in place with zero heap allocation.
///
/// Returns `false` if indices are out of bounds or `mv.from == mv.to`.
pub fn apply_reorder_move<T>(items: &mut [T], mv: ReorderMove) -> bool {
    if mv.from >= items.len() || mv.to >= items.len() || mv.from == mv.to {
        return false;
    }
    if mv.from < mv.to {
        items[mv.from..=mv.to].rotate_left(1);
    } else {
        items[mv.to..=mv.from].rotate_right(1);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_head_to_tail_commits_once() {
        let mut items = [10_u64, 20, 30, 40];
        let mut session = ReorderSession::new();
        assert!(session.can_click());

        assert!(session.begin(items[0], 0, items.len(), 6));
        assert!(session.is_active());
        assert!(!session.can_click());

        assert!(session.update_candidate(3, items.len()));
        // Backing slice is untouched during drag preview.
        assert_eq!(items, [10, 20, 30, 40]);
        let preview: [u64; 4] = core::array::from_fn(|i| items[session.preview_index(i, items.len())]);
        assert_eq!(preview, [20, 30, 40, 10]);

        let mv = session.confirm().expect("should emit single move");
        assert_eq!(mv, ReorderMove { key: 10, from: 0, to: 3 });
        assert!(apply_reorder_move(&mut items, mv));
        assert_eq!(items, [20, 30, 40, 10]);

        // Confirm again produces nothing; first click after drop is immediately allowed.
        assert_eq!(session.confirm(), None);
        assert!(session.can_click());
    }

    #[test]
    fn return_to_origin_emits_no_move() {
        let items = [1_u64, 2, 3];
        let mut session = ReorderSession::new();
        assert!(session.begin(items[1], 1, items.len(), 4));
        assert!(session.update_candidate(2, items.len()));
        assert!(session.update_candidate(1, items.len()));

        assert_eq!(session.confirm(), None);
        assert_eq!(items, [1, 2, 3]);
        assert!(session.can_click());
    }

    #[test]
    fn cancel_performs_zero_writes() {
        let items = [100_u64, 200, 300];
        let mut session = ReorderSession::new();
        assert!(session.begin(200, 1, items.len(), 2));
        assert!(session.move_by(-1, items.len()));
        assert_eq!(session.active().unwrap().to, 0);

        assert!(session.cancel());
        assert!(!session.cancel());
        assert_eq!(items, [100, 200, 300]);
        assert!(session.can_click());
    }

    #[test]
    fn removing_lifted_item_cancels_session() {
        let mut session = ReorderSession::new();
        assert!(session.begin(20, 1, 3, 0));
        assert!(session.update_candidate(2, 3));

        // Key 20 removed from backing list.
        let remaining = [10_u64, 30];
        assert!(session.sync_keys(&remaining));
        assert!(!session.is_active());
        assert!(session.can_click());
        assert_eq!(session.confirm(), None);
    }

    #[test]
    fn encoder_stepping_and_clamping() {
        let mut items = [1_u64, 2, 3, 4];
        let mut session = ReorderSession::new();
        assert!(session.begin(4, 3, items.len(), 0));

        assert!(session.move_by(-10, items.len()));
        assert_eq!(session.active().unwrap().to, 0);
        assert!(!session.move_by(-1, items.len()));

        let mv = session.confirm().unwrap();
        assert_eq!(mv, ReorderMove { key: 4, from: 3, to: 0 });
        assert!(apply_reorder_move(&mut items, mv));
        assert_eq!(items, [4, 1, 2, 3]);
    }
}
