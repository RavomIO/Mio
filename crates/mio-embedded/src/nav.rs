//! Fixed-capacity page navigation stack and state restoration (NAV-01).
//!
//! Stores only lightweight page identifiers, selected item indices, and scroll
//! anchors rather than full-screen pixel snapshots. Strictly `#![no_std]` and
//! zero-heap.

/// Saved view state for a single page entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct PageState {
    /// Currently selected/focused item index within the page.
    pub selected: u16,
    /// Scroll anchor (row index or pixel offset, non-negative after restore).
    pub scroll_anchor: i32,
}

impl PageState {
    /// Creates a new [`PageState`] with the given selected item and scroll anchor.
    #[inline]
    pub const fn new(selected: u16, scroll_anchor: i32) -> Self {
        Self {
            selected,
            scroll_anchor,
        }
    }

    /// Safely clamps this saved state to a current item count on page restore.
    ///
    /// When items were deleted while a detail page was open, the selected index
    /// falls back to the last remaining item (or `0` if the list is empty), and
    /// negative scroll anchors are clamped to `0`.
    #[inline]
    pub const fn clamp_to_items(self, item_count: usize) -> Self {
        if item_count == 0 {
            return Self {
                selected: 0,
                scroll_anchor: 0,
            };
        }
        let max_idx = if item_count - 1 > u16::MAX as usize {
            u16::MAX
        } else {
            (item_count - 1) as u16
        };
        Self {
            selected: if self.selected > max_idx {
                max_idx
            } else {
                self.selected
            },
            scroll_anchor: if self.scroll_anchor < 0 {
                0
            } else {
                self.scroll_anchor
            },
        }
    }
}

/// A single entry stored in [`NavStack`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct NavEntry<P> {
    /// Page identifier.
    pub page: P,
    /// Saved selection and scroll state.
    pub state: PageState,
}

impl<P: Copy> NavEntry<P> {
    /// Creates a new navigation entry.
    #[inline]
    pub const fn new(page: P, state: PageState) -> Self {
        Self { page, state }
    }
}

/// Error returned by [`NavStack`] operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum NavError {
    /// The stack is already at capacity; the current page was left unchanged.
    StackFull,
}

/// Outcome of calling [`NavStack::back`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum BackOutcome<P> {
    /// A top-level overlay/dialog was closed; the active page remains the same.
    ClosedOverlay,
    /// The previous page was popped and the caller should restore `to`.
    Popped {
        /// Page that was exited.
        from: NavEntry<P>,
        /// Newly active page to restore.
        to: NavEntry<P>,
    },
    /// Already on the root page; the host should handle back navigation.
    AtRoot,
}

/// Fixed-capacity page return stack with state restoration and overlay handling.
#[derive(Debug, Clone)]
pub struct NavStack<P: Copy, const N: usize> {
    entries: [Option<NavEntry<P>>; N],
    len: usize,
    overlay_open: bool,
}

impl<P: Copy + Eq, const N: usize> NavStack<P, N> {
    /// Creates a new stack containing the root page with default [`PageState`].
    ///
    /// # Panics
    ///
    /// Panics if `N == 0`.
    pub const fn new(root: P) -> Self {
        Self::with_state(root, PageState::new(0, 0))
    }

    /// Creates a new stack containing the root page with an explicit initial state.
    ///
    /// # Panics
    ///
    /// Panics if `N == 0`.
    pub const fn with_state(root: P, state: PageState) -> Self {
        assert!(N > 0, "NavStack capacity must be at least 1");
        let mut entries = [None; N];
        entries[0] = Some(NavEntry { page: root, state });
        Self {
            entries,
            len: 1,
            overlay_open: false,
        }
    }

    /// Maximum number of pages the stack can hold.
    #[inline]
    pub const fn capacity(&self) -> usize {
        N
    }

    /// Current stack depth (always `>= 1`).
    #[inline]
    pub const fn depth(&self) -> usize {
        self.len
    }

    /// Returns `true` if only the root page is on the stack.
    #[inline]
    pub const fn is_at_root(&self) -> bool {
        self.len == 1
    }

    /// Returns `true` if the stack cannot accept another `push`.
    #[inline]
    pub const fn is_full(&self) -> bool {
        self.len == N
    }

    /// Returns `true` if a top-level overlay/dialog is currently marked open.
    #[inline]
    pub const fn overlay_open(&self) -> bool {
        self.overlay_open
    }

    /// Sets whether a top-level overlay/dialog is open.
    ///
    /// While open, [`Self::back`] closes the overlay first before popping pages.
    #[inline]
    pub fn set_overlay_open(&mut self, open: bool) {
        self.overlay_open = open;
    }

    /// Returns the currently active page entry.
    #[inline]
    pub fn current(&self) -> &NavEntry<P> {
        self.entries[self.len - 1]
            .as_ref()
            .expect("NavStack always contains at least the root entry")
    }

    /// Returns a mutable reference to the currently active page entry.
    #[inline]
    pub fn current_mut(&mut self) -> &mut NavEntry<P> {
        self.entries[self.len - 1]
            .as_mut()
            .expect("NavStack always contains at least the root entry")
    }

    /// Returns the currently active page identifier.
    #[inline]
    pub fn current_page(&self) -> P {
        self.current().page
    }

    /// Updates the saved [`PageState`] of the currently active page.
    #[inline]
    pub fn save_state(&mut self, state: PageState) {
        self.current_mut().state = state;
    }

    /// Pushes a new page onto the stack.
    ///
    /// On [`NavError::StackFull`], the current page and stack are left unchanged.
    pub fn push(&mut self, page: P, state: PageState) -> Result<(), NavError> {
        if self.len >= N {
            return Err(NavError::StackFull);
        }
        self.entries[self.len] = Some(NavEntry { page, state });
        self.len += 1;
        Ok(())
    }

    /// Replaces the current top page with `page` and `state`, returning the previous entry.
    pub fn replace(&mut self, page: P, state: PageState) -> NavEntry<P> {
        let slot = &mut self.entries[self.len - 1];
        let prev = slot
            .take()
            .expect("NavStack always contains at least the root entry");
        *slot = Some(NavEntry { page, state });
        prev
    }

    /// Handles a back navigation action according to NAV-01:
    /// 1. If an overlay is open, closes it and returns [`BackOutcome::ClosedOverlay`].
    /// 2. If depth > 1, pops the top entry and returns [`BackOutcome::Popped`].
    /// 3. If on the root page, returns [`BackOutcome::AtRoot`] so the host can decide.
    pub fn back(&mut self) -> BackOutcome<P> {
        if self.overlay_open {
            self.overlay_open = false;
            return BackOutcome::ClosedOverlay;
        }
        if self.len <= 1 {
            return BackOutcome::AtRoot;
        }
        let from = self.entries[self.len - 1]
            .take()
            .expect("NavStack entry exists within len");
        self.len -= 1;
        let to = *self.current();
        BackOutcome::Popped { from, to }
    }

    /// Clamps the current page's saved state to `item_count` and returns it.
    pub fn restore_current(&mut self, item_count: usize) -> PageState {
        let clamped = self.current().state.clamp_to_items(item_count);
        self.current_mut().state = clamped;
        clamped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Page {
        Home,
        Settings,
        Brightness,
        About,
    }

    #[test]
    fn settings_to_detail_and_back_preserves_state() {
        let mut nav = NavStack::<Page, 4>::new(Page::Home);
        assert!(nav.is_at_root());
        assert_eq!(nav.depth(), 1);

        nav.push(Page::Settings, PageState::new(0, 0)).unwrap();
        // User scrolls to row 4, anchor 3 in Settings before entering Brightness.
        nav.save_state(PageState::new(4, 3));
        nav.push(Page::Brightness, PageState::new(1, 0)).unwrap();
        assert_eq!(nav.depth(), 3);
        assert_eq!(nav.current_page(), Page::Brightness);

        let outcome = nav.back();
        assert_eq!(
            outcome,
            BackOutcome::Popped {
                from: NavEntry::new(Page::Brightness, PageState::new(1, 0)),
                to: NavEntry::new(Page::Settings, PageState::new(4, 3)),
            }
        );
        assert_eq!(nav.current_page(), Page::Settings);
        assert_eq!(nav.current().state, PageState::new(4, 3));
    }

    #[test]
    fn deleted_item_safely_clamps_restored_state() {
        let mut nav = NavStack::<Page, 4>::new(Page::Settings);
        nav.save_state(PageState::new(5, 4));
        nav.push(Page::Brightness, PageState::new(0, 0)).unwrap();

        assert!(matches!(nav.back(), BackOutcome::Popped { .. }));
        // Suppose 3 items were deleted, leaving only 3 items (indices 0..=2).
        let restored = nav.restore_current(3);
        assert_eq!(restored, PageState::new(2, 4));

        // All items deleted.
        let empty = nav.restore_current(0);
        assert_eq!(empty, PageState::new(0, 0));

        // Negative scroll anchor clamped to 0.
        assert_eq!(
            PageState::new(2, -10).clamp_to_items(5),
            PageState::new(2, 0)
        );
    }

    #[test]
    fn root_back_delegates_to_host_and_full_stack_keeps_current() {
        let mut nav = NavStack::<Page, 2>::new(Page::Home);
        assert_eq!(nav.back(), BackOutcome::AtRoot);
        assert_eq!(nav.current_page(), Page::Home);

        nav.push(Page::Settings, PageState::new(2, 1)).unwrap();
        assert!(nav.is_full());

        let err = nav.push(Page::Brightness, PageState::new(0, 0));
        assert_eq!(err, Err(NavError::StackFull));
        assert_eq!(nav.depth(), 2);
        assert_eq!(nav.current_page(), Page::Settings);
        assert_eq!(nav.current().state, PageState::new(2, 1));
    }

    #[test]
    fn replace_and_overlay_lifecycle() {
        let mut nav = NavStack::<Page, 3>::new(Page::Home);
        nav.push(Page::Settings, PageState::new(1, 0)).unwrap();

        let prev = nav.replace(Page::About, PageState::new(0, 0));
        assert_eq!(prev, NavEntry::new(Page::Settings, PageState::new(1, 0)));
        assert_eq!(nav.depth(), 2);
        assert_eq!(nav.current_page(), Page::About);

        nav.set_overlay_open(true);
        assert_eq!(nav.back(), BackOutcome::ClosedOverlay);
        assert!(!nav.overlay_open());
        assert_eq!(nav.current_page(), Page::About);
        assert_eq!(nav.depth(), 2);
    }
}
