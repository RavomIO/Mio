//! APG-style feed reading position and incremental loading boundary state.
//!
//! Tracks a stable item identifier (`u64`) for the focused article and
//! per-boundary loading states (`Start` / `End`) so async data sources can
//! prepend or append batches without interrupting the reader's current focus.

/// Which edge of the loaded feed window is being requested.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum FeedBoundary {
    /// Older or newer items before the first loaded entry.
    Start,
    /// More items after the last loaded entry.
    End,
}

/// Async loading state for a single [`FeedBoundary`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum BoundaryState {
    /// No request in flight; more items may exist.
    #[default]
    Idle,
    /// A request for this boundary is currently in flight.
    Loading,
    /// The previous request failed; retrying is allowed.
    Failed,
    /// No further items exist beyond this boundary.
    Exhausted,
}

/// Action returned by [`FeedState`] navigation and boundary methods.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum FeedAction {
    /// No navigation or loading action is needed.
    None,
    /// Focus moved to the item with this stable identifier.
    FocusItem(u64),
    /// Caller should start an async load for the given boundary.
    RequestMore(FeedBoundary),
}

/// Zero-heap reading position and boundary loader state for a feed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct FeedState {
    focused_id: Option<u64>,
    known_len: usize,
    total_len: Option<usize>,
    start_boundary: BoundaryState,
    end_boundary: BoundaryState,
}

impl Default for FeedState {
    fn default() -> Self {
        Self::new()
    }
}

impl FeedState {
    /// Creates an empty feed state with unknown total length.
    #[inline]
    pub const fn new() -> Self {
        Self {
            focused_id: None,
            known_len: 0,
            total_len: None,
            start_boundary: BoundaryState::Idle,
            end_boundary: BoundaryState::Idle,
        }
    }

    /// Sets the known total item count (`None` when the end is unknown).
    #[inline]
    pub const fn with_total_len(mut self, total_len: Option<usize>) -> Self {
        self.total_len = total_len;
        self
    }

    /// Returns the stable identifier of the currently focused item, if any.
    #[inline]
    pub const fn focused_id(&self) -> Option<u64> {
        self.focused_id
    }

    /// Returns the number of currently loaded items.
    #[inline]
    pub const fn known_len(&self) -> usize {
        self.known_len
    }

    /// Returns the known total item count (`None` if unknown).
    #[inline]
    pub const fn total_len(&self) -> Option<usize> {
        self.total_len
    }

    /// Returns the loading state for `boundary`.
    #[inline]
    pub const fn boundary_state(&self, boundary: FeedBoundary) -> BoundaryState {
        match boundary {
            FeedBoundary::Start => self.start_boundary,
            FeedBoundary::End => self.end_boundary,
        }
    }

    /// Returns `true` if a request is currently in flight for `boundary`.
    #[inline]
    pub const fn is_loading(&self, boundary: FeedBoundary) -> bool {
        matches!(self.boundary_state(boundary), BoundaryState::Loading)
    }

    /// Sets focus directly to a stable item identifier.
    #[inline]
    pub fn set_focused(&mut self, id: u64) {
        self.focused_id = Some(id);
    }

    /// Updates `known_len` from the current slice of loaded item IDs.
    ///
    /// Existing focus is preserved across insertions (including prepends above
    /// the current article). Only when no item is focused yet does this focus
    /// the first item in `items`.
    pub fn sync_items(&mut self, items: &[u64]) {
        self.known_len = items.len();
        if self.focused_id.is_none()
            && let Some(&first) = items.first()
        {
            self.focused_id = Some(first);
        }
    }

    /// Resolves the current index of the focused item in `items`.
    pub fn resolve_index(&self, items: &[u64]) -> Option<usize> {
        let target = self.focused_id?;
        items.iter().position(|&id| id == target)
    }

    /// Moves focus to the next item, or requests more items at the end boundary.
    pub fn move_next(&mut self, items: &[u64]) -> FeedAction {
        self.known_len = items.len();
        if items.is_empty() {
            return self.request_boundary(FeedBoundary::End);
        }
        let Some(focused) = self.focused_id else {
            let first = items[0];
            self.focused_id = Some(first);
            return FeedAction::FocusItem(first);
        };
        let Some(idx) = items.iter().position(|&id| id == focused) else {
            return FeedAction::None;
        };
        if let Some(&next) = items.get(idx + 1) {
            self.focused_id = Some(next);
            FeedAction::FocusItem(next)
        } else {
            self.request_boundary(FeedBoundary::End)
        }
    }

    /// Moves focus to the previous item, or requests more items at the start boundary.
    pub fn move_prev(&mut self, items: &[u64]) -> FeedAction {
        self.known_len = items.len();
        if items.is_empty() {
            return self.request_boundary(FeedBoundary::Start);
        }
        let Some(focused) = self.focused_id else {
            let first = items[0];
            self.focused_id = Some(first);
            return FeedAction::FocusItem(first);
        };
        let Some(idx) = items.iter().position(|&id| id == focused) else {
            return FeedAction::None;
        };
        if idx > 0 {
            let prev = items[idx - 1];
            self.focused_id = Some(prev);
            FeedAction::FocusItem(prev)
        } else {
            self.request_boundary(FeedBoundary::Start)
        }
    }

    /// Requests loading more items at `boundary` unless already loading or exhausted.
    pub fn request_boundary(&mut self, boundary: FeedBoundary) -> FeedAction {
        let slot = self.boundary_slot(boundary);
        match *slot {
            BoundaryState::Idle | BoundaryState::Failed => {
                *slot = BoundaryState::Loading;
                FeedAction::RequestMore(boundary)
            }
            BoundaryState::Loading | BoundaryState::Exhausted => FeedAction::None,
        }
    }

    /// Marks an in-flight load for `boundary` as finished.
    pub fn finish_load(&mut self, boundary: FeedBoundary, has_more: bool) {
        *self.boundary_slot(boundary) = if has_more {
            BoundaryState::Idle
        } else {
            BoundaryState::Exhausted
        };
    }

    /// Marks an in-flight load for `boundary` as failed without altering focus.
    pub fn fail_load(&mut self, boundary: FeedBoundary) {
        *self.boundary_slot(boundary) = BoundaryState::Failed;
    }

    /// Retries a boundary only when it is in [`BoundaryState::Failed`].
    pub fn retry_boundary(&mut self, boundary: FeedBoundary) -> FeedAction {
        let slot = self.boundary_slot(boundary);
        if *slot == BoundaryState::Failed {
            *slot = BoundaryState::Loading;
            FeedAction::RequestMore(boundary)
        } else {
            FeedAction::None
        }
    }

    fn boundary_slot(&mut self, boundary: FeedBoundary) -> &mut BoundaryState {
        match boundary {
            FeedBoundary::Start => &mut self.start_boundary,
            FeedBoundary::End => &mut self.end_boundary,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cross_batch_navigation_with_unknown_end() {
        let mut feed = FeedState::new();
        assert_eq!(feed.total_len(), None);

        let batch1 = [10, 20];
        feed.sync_items(&batch1);
        assert_eq!(feed.focused_id(), Some(10));
        assert_eq!(feed.resolve_index(&batch1), Some(0));

        assert_eq!(feed.move_next(&batch1), FeedAction::FocusItem(20));
        assert_eq!(
            feed.move_next(&batch1),
            FeedAction::RequestMore(FeedBoundary::End)
        );
        assert!(feed.is_loading(FeedBoundary::End));

        // Duplicate request on the same in-flight boundary is suppressed.
        assert_eq!(feed.move_next(&batch1), FeedAction::None);
        assert_eq!(feed.request_boundary(FeedBoundary::End), FeedAction::None);

        // Append second batch while end remains unknown.
        let batch2 = [10, 20, 30, 40];
        feed.finish_load(FeedBoundary::End, true);
        feed.sync_items(&batch2);
        assert_eq!(feed.focused_id(), Some(20));
        assert_eq!(feed.move_next(&batch2), FeedAction::FocusItem(30));
        assert_eq!(feed.move_next(&batch2), FeedAction::FocusItem(40));

        // Exhausted end no longer triggers requests.
        assert_eq!(
            feed.move_next(&batch2),
            FeedAction::RequestMore(FeedBoundary::End)
        );
        feed.finish_load(FeedBoundary::End, false);
        assert_eq!(
            feed.boundary_state(FeedBoundary::End),
            BoundaryState::Exhausted
        );
        assert_eq!(feed.move_next(&batch2), FeedAction::None);
    }

    #[test]
    fn prepend_above_preserves_focus() {
        let mut feed = FeedState::new();
        let initial = [100, 101];
        feed.sync_items(&initial);
        feed.set_focused(101);

        let prepended = [98, 99, 100, 101];
        feed.sync_items(&prepended);
        assert_eq!(feed.focused_id(), Some(101));
        assert_eq!(feed.resolve_index(&prepended), Some(3));
        assert_eq!(feed.move_prev(&prepended), FeedAction::FocusItem(100));
    }

    #[test]
    fn failure_keeps_focus_and_allows_retry() {
        let mut feed = FeedState::new();
        let items = [1, 2];
        feed.sync_items(&items);
        feed.set_focused(2);

        assert_eq!(
            feed.move_next(&items),
            FeedAction::RequestMore(FeedBoundary::End)
        );
        feed.fail_load(FeedBoundary::End);

        // Focus is preserved and does not jump to first item.
        assert_eq!(feed.focused_id(), Some(2));
        assert_eq!(
            feed.boundary_state(FeedBoundary::End),
            BoundaryState::Failed
        );

        // Retry triggers a single new request.
        assert_eq!(
            feed.retry_boundary(FeedBoundary::End),
            FeedAction::RequestMore(FeedBoundary::End)
        );
        assert!(feed.is_loading(FeedBoundary::End));
        assert_eq!(feed.retry_boundary(FeedBoundary::End), FeedAction::None);
    }

    #[test]
    fn start_boundary_loads_once_per_attempt() {
        let mut feed = FeedState::new();
        let items = [50, 51];
        feed.sync_items(&items);

        assert_eq!(
            feed.move_prev(&items),
            FeedAction::RequestMore(FeedBoundary::Start)
        );
        assert_eq!(feed.move_prev(&items), FeedAction::None);
        feed.finish_load(FeedBoundary::Start, false);
        assert_eq!(
            feed.boundary_state(FeedBoundary::Start),
            BoundaryState::Exhausted
        );
        assert_eq!(feed.move_prev(&items), FeedAction::None);
    }
}
