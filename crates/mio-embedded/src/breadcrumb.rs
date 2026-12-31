//! Read-only breadcrumb path view and ancestor-jump state machine.
//!
//! Designed for `#![no_std]`, zero-heap embedded UIs where deep navigation
//! stacks need direct ancestor return, narrow-screen collapsing, and
//! draft-confirmation guards before leaving the current page.

/// A single breadcrumb entry identified by a unique page `id`.
///
/// Duplicate `label` strings are always distinguished by `id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct CrumbItem<'a> {
    /// Stable identity of this page instance in the navigation stack.
    pub id: u32,
    /// Display label (not required to be unique across the stack).
    pub label: &'a str,
}

impl<'a> CrumbItem<'a> {
    /// Creates a new breadcrumb item.
    #[inline]
    pub const fn new(id: u32, label: &'a str) -> Self {
        Self { id, label }
    }
}

/// Read-only view of a navigation path, optionally collapsed for narrow screens.
///
/// When `narrow` is `true` and the path has more than two entries, [`Self::visible`]
/// retains the nearest parent and the current page, while older ancestors are
/// placed in [`Self::collapsed`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BreadcrumbView<'a> {
    /// Older ancestors folded into an overflow menu on narrow screens.
    pub collapsed: &'a [CrumbItem<'a>],
    /// Entries rendered directly in the breadcrumb bar.
    pub visible: &'a [CrumbItem<'a>],
}

impl<'a> BreadcrumbView<'a> {
    /// Builds a read-only breadcrumb view from a full path slice.
    #[inline]
    pub const fn from_path(path: &'a [CrumbItem<'a>], narrow: bool) -> Self {
        if narrow && path.len() > 2 {
            let split = path.len() - 2;
            let (collapsed, visible) = path.split_at(split);
            Self { collapsed, visible }
        } else {
            Self {
                collapsed: &[],
                visible: path,
            }
        }
    }

    /// Returns `true` if one or more older ancestors are collapsed.
    #[inline]
    pub const fn is_collapsed(&self) -> bool {
        !self.collapsed.is_empty()
    }

    /// Number of collapsed ancestor entries.
    #[inline]
    pub const fn collapsed_count(&self) -> usize {
        self.collapsed.len()
    }

    /// Returns the current (last) page in the path, if non-empty.
    #[inline]
    pub const fn current(&self) -> Option<CrumbItem<'a>> {
        self.visible.last().copied()
    }

    /// Returns the nearest parent page, if at least two pages are in the path.
    #[inline]
    pub const fn parent(&self) -> Option<CrumbItem<'a>> {
        if self.visible.len() >= 2 {
            Some(self.visible[self.visible.len() - 2])
        } else {
            None
        }
    }

    /// Resolves a page identity to its [`CrumbItem`] across both collapsed and visible slices.
    pub fn item_by_id(&self, id: u32) -> Option<CrumbItem<'a>> {
        self.collapsed
            .iter()
            .chain(self.visible.iter())
            .copied()
            .find(|item| item.id == id)
    }
}

/// Whether leaving the current page requires draft confirmation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum LeaveGuard {
    /// Safe to leave immediately without prompting.
    Clean,
    /// Unsaved draft exists; user must confirm before popping the stack.
    NeedsConfirm,
}

/// User decision for a pending draft-confirmation prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ConfirmChoice {
    /// Discard/leave the current page and complete the pending jump.
    ConfirmLeave,
    /// Stay on the current page and cancel the pending jump.
    CancelLeave,
}

/// Result of requesting or resolving a breadcrumb ancestor jump.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum NavOutcome {
    /// Remained on the current page (e.g. confirmation cancelled or none pending).
    Stayed,
    /// Jumped directly to the target ancestor and restored its saved focus id.
    Left {
        target_id: u32,
        target_depth: usize,
        restored_focus: u32,
    },
    /// Jump is held waiting for draft confirmation via [`BreadcrumbNav::resolve_confirm`].
    PendingConfirm { target_id: u32, target_depth: usize },
    /// Target page identity is not present in the current stack.
    TargetNotFound,
    /// Target page is already the current page at the top of the stack.
    AlreadyCurrent,
}

/// Fixed-capacity breadcrumb navigation stack tracking page identity and focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BreadcrumbNav<const N: usize> {
    /// `(page_id, saved_focus_id)` entries from root (`0`) to current (`len - 1`).
    stack: [(u32, u32); N],
    len: usize,
    active_focus: u32,
    pending: Option<(u32, usize)>,
}

impl<const N: usize> Default for BreadcrumbNav<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> BreadcrumbNav<N> {
    /// Creates an empty navigation stack.
    #[inline]
    pub const fn new() -> Self {
        Self {
            stack: [(0, 0); N],
            len: 0,
            active_focus: 0,
            pending: None,
        }
    }

    /// Current stack depth.
    #[inline]
    pub const fn depth(&self) -> usize {
        self.len
    }

    /// Returns the identity of the current (top) page, if non-empty.
    #[inline]
    pub const fn current_id(&self) -> Option<u32> {
        if self.len == 0 {
            None
        } else {
            Some(self.stack[self.len - 1].0)
        }
    }

    /// Returns the active focus widget id on the current page.
    #[inline]
    pub const fn active_focus(&self) -> u32 {
        self.active_focus
    }

    /// Returns the target page id awaiting draft confirmation, if any.
    #[inline]
    pub const fn pending_target(&self) -> Option<u32> {
        match self.pending {
            Some((id, _)) => Some(id),
            None => None,
        }
    }

    /// Updates the active focus id on the current page.
    #[inline]
    pub fn set_focus(&mut self, focus_id: u32) {
        self.active_focus = focus_id;
    }

    /// Pushes a new page onto the stack, saving the current page's focus id.
    ///
    /// Returns `false` if the fixed-capacity stack is full.
    pub fn push(&mut self, page_id: u32, entry_focus: u32) -> bool {
        if self.len >= N {
            return false;
        }
        if self.len > 0 {
            self.stack[self.len - 1].1 = self.active_focus;
        }
        self.stack[self.len] = (page_id, entry_focus);
        self.len += 1;
        self.active_focus = entry_focus;
        self.pending = None;
        true
    }

    /// Requests jumping directly to an ancestor identified by `target_id`.
    ///
    /// Duplicate labels are never matched; lookup is strictly by `target_id`.
    pub fn request_jump(&mut self, target_id: u32, guard: LeaveGuard) -> NavOutcome {
        let Some(idx) = self.stack[..self.len]
            .iter()
            .position(|&(id, _)| id == target_id)
        else {
            return NavOutcome::TargetNotFound;
        };
        if idx + 1 == self.len {
            return NavOutcome::AlreadyCurrent;
        }
        match guard {
            LeaveGuard::NeedsConfirm => {
                self.pending = Some((target_id, idx));
                NavOutcome::PendingConfirm {
                    target_id,
                    target_depth: idx,
                }
            }
            LeaveGuard::Clean => self.apply_jump(target_id, idx),
        }
    }

    /// Resolves a pending draft-confirmation jump.
    pub fn resolve_confirm(&mut self, choice: ConfirmChoice) -> NavOutcome {
        let Some((target_id, idx)) = self.pending.take() else {
            return NavOutcome::Stayed;
        };
        match choice {
            ConfirmChoice::CancelLeave => NavOutcome::Stayed,
            ConfirmChoice::ConfirmLeave => self.apply_jump(target_id, idx),
        }
    }

    fn apply_jump(&mut self, target_id: u32, idx: usize) -> NavOutcome {
        let restored_focus = self.stack[idx].1;
        self.len = idx + 1;
        self.active_focus = restored_focus;
        self.pending = None;
        NavOutcome::Left {
            target_id,
            target_depth: idx,
            restored_focus,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_labels_are_distinguished_by_id() {
        let path = [
            CrumbItem::new(10, "Settings"),
            CrumbItem::new(20, "Network"),
            CrumbItem::new(30, "Settings"),
            CrumbItem::new(40, "IPv4"),
        ];
        let view = BreadcrumbView::from_path(&path, false);
        assert_eq!(view.item_by_id(10).map(|i| i.id), Some(10));
        assert_eq!(view.item_by_id(30).map(|i| i.id), Some(30));

        let mut nav: BreadcrumbNav<8> = BreadcrumbNav::new();
        assert!(nav.push(10, 101));
        nav.set_focus(105);
        assert!(nav.push(20, 201));
        nav.set_focus(205);
        assert!(nav.push(30, 301));
        nav.set_focus(305);
        assert!(nav.push(40, 401));

        // Jump to the first "Settings" (id=10), not the second (id=30).
        let outcome = nav.request_jump(10, LeaveGuard::Clean);
        assert_eq!(
            outcome,
            NavOutcome::Left {
                target_id: 10,
                target_depth: 0,
                restored_focus: 105,
            }
        );
        assert_eq!(nav.depth(), 1);
        assert_eq!(nav.current_id(), Some(10));
        assert_eq!(nav.active_focus(), 105);
    }

    #[test]
    fn narrow_view_keeps_parent_and_current_and_collapses_older() {
        let path = [
            CrumbItem::new(1, "Home"),
            CrumbItem::new(2, "System"),
            CrumbItem::new(3, "Display"),
            CrumbItem::new(4, "Brightness"),
        ];
        let narrow = BreadcrumbView::from_path(&path, true);
        assert!(narrow.is_collapsed());
        assert_eq!(narrow.collapsed_count(), 2);
        assert_eq!(narrow.collapsed, &path[..2]);
        assert_eq!(narrow.visible, &path[2..]);
        assert_eq!(narrow.parent(), Some(path[2]));
        assert_eq!(narrow.current(), Some(path[3]));

        // Selecting a collapsed item jumps directly to it and restores focus.
        let mut nav: BreadcrumbNav<8> = BreadcrumbNav::new();
        nav.push(1, 10);
        nav.set_focus(12);
        nav.push(2, 20);
        nav.push(3, 30);
        nav.push(4, 40);

        let selected = narrow.collapsed[0].id;
        assert_eq!(
            nav.request_jump(selected, LeaveGuard::Clean),
            NavOutcome::Left {
                target_id: 1,
                target_depth: 0,
                restored_focus: 12,
            }
        );
        assert_eq!(nav.depth(), 1);
        assert_eq!(nav.active_focus(), 12);
    }

    #[test]
    fn draft_confirm_cancel_keeps_stack_and_focus() {
        let mut nav: BreadcrumbNav<8> = BreadcrumbNav::new();
        nav.push(1, 10);
        nav.set_focus(11);
        nav.push(2, 20);
        nav.push(3, 30);
        nav.set_focus(35);

        assert_eq!(
            nav.request_jump(1, LeaveGuard::NeedsConfirm),
            NavOutcome::PendingConfirm {
                target_id: 1,
                target_depth: 0,
            }
        );
        assert_eq!(nav.pending_target(), Some(1));
        assert_eq!(nav.resolve_confirm(ConfirmChoice::CancelLeave), NavOutcome::Stayed);
        assert_eq!(nav.depth(), 3);
        assert_eq!(nav.current_id(), Some(3));
        assert_eq!(nav.active_focus(), 35);
        assert_eq!(nav.pending_target(), None);

        // Request again and confirm leave.
        assert_eq!(
            nav.request_jump(1, LeaveGuard::NeedsConfirm),
            NavOutcome::PendingConfirm {
                target_id: 1,
                target_depth: 0,
            }
        );
        assert_eq!(
            nav.resolve_confirm(ConfirmChoice::ConfirmLeave),
            NavOutcome::Left {
                target_id: 1,
                target_depth: 0,
                restored_focus: 11,
            }
        );
        assert_eq!(nav.depth(), 1);
        assert_eq!(nav.current_id(), Some(1));
        assert_eq!(nav.active_focus(), 11);
    }
}
