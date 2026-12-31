//! `#![no_std]`, zero-heap group-level focus navigation for single- and multi-select toggle groups.
//!
//! A toggle group exposes a single external tab stop: entering from outside restores the
//! remembered active enabled item (or falls back to the first enabled item), arrow/Home/End keys
//! move strictly among enabled items inside the group, confirm updates caller-provided selection
//! storage, and cancel leaves selection unchanged.

/// Logical key event consumed by [`ToggleGroupState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ToggleGroupKey {
    /// External forward focus step (e.g. Tab / encoder next outside edit mode).
    NextTab,
    /// External backward focus step (e.g. Shift+Tab / encoder prev outside edit mode).
    PrevTab,
    /// Move focus to the next enabled item within the group, wrapping around.
    ArrowNext,
    /// Move focus to the previous enabled item within the group, wrapping around.
    ArrowPrev,
    /// Move focus to the first enabled item within the group.
    Home,
    /// Move focus to the last enabled item within the group.
    End,
    /// Activate the currently focused item (Space / Enter / encoder click).
    Confirm,
    /// Cancel/leave the group without changing selection (Escape / back).
    Cancel,
}

/// Outcome returned after feeding a [`ToggleGroupKey`] into [`ToggleGroupState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ToggleGroupAction {
    /// No state transition occurred.
    None,
    /// Focus entered the group at the given enabled item index.
    Entered(usize),
    /// Focus moved within the group to the given enabled item index.
    Moved(usize),
    /// Focus exited the group forward in a single tab stop.
    ExitedForward,
    /// Focus exited the group backward in a single tab stop.
    ExitedBackward,
    /// Caller selection storage changed for `index`.
    SelectionChanged { index: usize, selected: bool },
    /// Cancel was pressed; selection was left unchanged.
    Cancelled,
}

/// Persistent roving-focus state for a toggle group.
///
/// The group owns only its remembered active index and focus flag; item enabled flags and
/// selection storage live with the caller so this stays strictly `#![no_std]` and zero-heap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ToggleGroupState {
    active: Option<usize>,
    focused: bool,
}

impl ToggleGroupState {
    /// Creates an unfocused toggle group state with no remembered active item.
    #[inline]
    pub const fn new() -> Self {
        Self {
            active: None,
            focused: false,
        }
    }

    /// Returns `true` when focus is currently inside this toggle group.
    #[inline]
    pub const fn is_focused(&self) -> bool {
        self.focused
    }

    /// Returns the remembered active item index, if any.
    #[inline]
    pub const fn active(&self) -> Option<usize> {
        self.active
    }

    /// Reconciles the active index against the current `enabled` flags.
    ///
    /// If the remembered active item is now disabled or out of bounds, moves to the next enabled
    /// item (wrapping). If all items are disabled, clears `active` and `focused`.
    pub fn sync_enabled(&mut self, enabled: &[bool]) -> Option<usize> {
        let len = enabled.len();
        if len == 0 {
            self.active = None;
            self.focused = false;
            return None;
        }
        if let Some(idx) = self.active {
            if idx < len && enabled[idx] {
                return Some(idx);
            }
            let next = find_next_enabled(enabled, idx);
            self.active = next;
            if next.is_none() {
                self.focused = false;
            }
            return next;
        }
        let first = find_first_enabled(enabled);
        self.active = first;
        if first.is_none() {
            self.focused = false;
        }
        first
    }

    /// Enters the group from outside, restoring the remembered active item if still enabled.
    ///
    /// If every item is disabled (or `enabled` is empty), the group is skipped and
    /// [`ToggleGroupAction::ExitedForward`] is returned.
    pub fn enter(&mut self, enabled: &[bool]) -> ToggleGroupAction {
        self.enter_with_exit(enabled, ToggleGroupAction::ExitedForward)
    }

    fn enter_with_exit(
        &mut self,
        enabled: &[bool],
        skip_action: ToggleGroupAction,
    ) -> ToggleGroupAction {
        match self.sync_enabled(enabled) {
            Some(idx) => {
                self.focused = true;
                ToggleGroupAction::Entered(idx)
            }
            None => {
                self.focused = false;
                skip_action
            }
        }
    }

    /// Handles a key event in single-select (mutually exclusive) mode.
    ///
    /// Confirming an unselected item selects it and clears any previous selection; confirming the
    /// currently selected item deselects it (`None`).
    pub fn handle_key_single(
        &mut self,
        key: ToggleGroupKey,
        enabled: &[bool],
        selected: &mut Option<usize>,
    ) -> ToggleGroupAction {
        let Some(idx) = self.sync_enabled(enabled) else {
            return match key {
                ToggleGroupKey::PrevTab => ToggleGroupAction::ExitedBackward,
                ToggleGroupKey::NextTab => ToggleGroupAction::ExitedForward,
                ToggleGroupKey::Cancel => ToggleGroupAction::Cancelled,
                _ => ToggleGroupAction::None,
            };
        };

        match key {
            ToggleGroupKey::NextTab => {
                if self.focused {
                    self.focused = false;
                    ToggleGroupAction::ExitedForward
                } else {
                    self.enter_with_exit(enabled, ToggleGroupAction::ExitedForward)
                }
            }
            ToggleGroupKey::PrevTab => {
                if self.focused {
                    self.focused = false;
                    ToggleGroupAction::ExitedBackward
                } else {
                    self.enter_with_exit(enabled, ToggleGroupAction::ExitedBackward)
                }
            }
            ToggleGroupKey::ArrowNext if self.focused => {
                let next = find_next_enabled(enabled, idx).unwrap_or(idx);
                self.active = Some(next);
                ToggleGroupAction::Moved(next)
            }
            ToggleGroupKey::ArrowPrev if self.focused => {
                let prev = find_prev_enabled(enabled, idx).unwrap_or(idx);
                self.active = Some(prev);
                ToggleGroupAction::Moved(prev)
            }
            ToggleGroupKey::Home if self.focused => {
                let first = find_first_enabled(enabled).unwrap_or(idx);
                self.active = Some(first);
                ToggleGroupAction::Moved(first)
            }
            ToggleGroupKey::End if self.focused => {
                let last = find_last_enabled(enabled).unwrap_or(idx);
                self.active = Some(last);
                ToggleGroupAction::Moved(last)
            }
            ToggleGroupKey::Confirm if self.focused => {
                let now_selected = if *selected == Some(idx) {
                    *selected = None;
                    false
                } else {
                    *selected = Some(idx);
                    true
                };
                ToggleGroupAction::SelectionChanged {
                    index: idx,
                    selected: now_selected,
                }
            }
            ToggleGroupKey::Cancel if self.focused => {
                self.focused = false;
                ToggleGroupAction::Cancelled
            }
            _ => ToggleGroupAction::None,
        }
    }

    /// Handles a key event in multi-select mode using caller-provided `selected` storage.
    ///
    /// Confirming toggles `selected[idx]` without affecting other items.
    pub fn handle_key_multi(
        &mut self,
        key: ToggleGroupKey,
        enabled: &[bool],
        selected: &mut [bool],
    ) -> ToggleGroupAction {
        let Some(idx) = self.sync_enabled(enabled) else {
            return match key {
                ToggleGroupKey::PrevTab => ToggleGroupAction::ExitedBackward,
                ToggleGroupKey::NextTab => ToggleGroupAction::ExitedForward,
                ToggleGroupKey::Cancel => ToggleGroupAction::Cancelled,
                _ => ToggleGroupAction::None,
            };
        };

        match key {
            ToggleGroupKey::NextTab => {
                if self.focused {
                    self.focused = false;
                    ToggleGroupAction::ExitedForward
                } else {
                    self.enter_with_exit(enabled, ToggleGroupAction::ExitedForward)
                }
            }
            ToggleGroupKey::PrevTab => {
                if self.focused {
                    self.focused = false;
                    ToggleGroupAction::ExitedBackward
                } else {
                    self.enter_with_exit(enabled, ToggleGroupAction::ExitedBackward)
                }
            }
            ToggleGroupKey::ArrowNext if self.focused => {
                let next = find_next_enabled(enabled, idx).unwrap_or(idx);
                self.active = Some(next);
                ToggleGroupAction::Moved(next)
            }
            ToggleGroupKey::ArrowPrev if self.focused => {
                let prev = find_prev_enabled(enabled, idx).unwrap_or(idx);
                self.active = Some(prev);
                ToggleGroupAction::Moved(prev)
            }
            ToggleGroupKey::Home if self.focused => {
                let first = find_first_enabled(enabled).unwrap_or(idx);
                self.active = Some(first);
                ToggleGroupAction::Moved(first)
            }
            ToggleGroupKey::End if self.focused => {
                let last = find_last_enabled(enabled).unwrap_or(idx);
                self.active = Some(last);
                ToggleGroupAction::Moved(last)
            }
            ToggleGroupKey::Confirm if self.focused => {
                if let Some(slot) = selected.get_mut(idx) {
                    *slot = !*slot;
                    ToggleGroupAction::SelectionChanged {
                        index: idx,
                        selected: *slot,
                    }
                } else {
                    ToggleGroupAction::None
                }
            }
            ToggleGroupKey::Cancel if self.focused => {
                self.focused = false;
                ToggleGroupAction::Cancelled
            }
            _ => ToggleGroupAction::None,
        }
    }
}

fn find_first_enabled(enabled: &[bool]) -> Option<usize> {
    enabled.iter().position(|&e| e)
}

fn find_last_enabled(enabled: &[bool]) -> Option<usize> {
    enabled.iter().rposition(|&e| e)
}

fn find_next_enabled(enabled: &[bool], from: usize) -> Option<usize> {
    let len = enabled.len();
    if len == 0 {
        return None;
    }
    for offset in 1..=len {
        let idx = (from + offset) % len;
        if enabled[idx] {
            return Some(idx);
        }
    }
    None
}

fn find_prev_enabled(enabled: &[bool], from: usize) -> Option<usize> {
    let len = enabled.len();
    if len == 0 {
        return None;
    }
    for offset in 1..=len {
        let idx = (from + len - (offset % len)) % len;
        if enabled[idx] {
            return Some(idx);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_select_is_mutually_exclusive_and_toggles_off() {
        let enabled = [true, true, true];
        let mut selected = None;
        let mut group = ToggleGroupState::new();

        assert_eq!(
            group.handle_key_single(ToggleGroupKey::NextTab, &enabled, &mut selected),
            ToggleGroupAction::Entered(0)
        );
        assert_eq!(
            group.handle_key_single(ToggleGroupKey::Confirm, &enabled, &mut selected),
            ToggleGroupAction::SelectionChanged {
                index: 0,
                selected: true
            }
        );
        assert_eq!(selected, Some(0));

        assert_eq!(
            group.handle_key_single(ToggleGroupKey::ArrowNext, &enabled, &mut selected),
            ToggleGroupAction::Moved(1)
        );
        assert_eq!(
            group.handle_key_single(ToggleGroupKey::Confirm, &enabled, &mut selected),
            ToggleGroupAction::SelectionChanged {
                index: 1,
                selected: true
            }
        );
        assert_eq!(selected, Some(1));

        // Pressing confirm on the already selected item deselects it.
        assert_eq!(
            group.handle_key_single(ToggleGroupKey::Confirm, &enabled, &mut selected),
            ToggleGroupAction::SelectionChanged {
                index: 1,
                selected: false
            }
        );
        assert_eq!(selected, None);
    }

    #[test]
    fn multi_select_preserves_other_selections() {
        let enabled = [true, true, true];
        let mut selected = [false, false, false];
        let mut group = ToggleGroupState::new();

        assert_eq!(group.enter(&enabled), ToggleGroupAction::Entered(0));
        assert_eq!(
            group.handle_key_multi(ToggleGroupKey::Confirm, &enabled, &mut selected),
            ToggleGroupAction::SelectionChanged {
                index: 0,
                selected: true
            }
        );
        assert_eq!(
            group.handle_key_multi(ToggleGroupKey::End, &enabled, &mut selected),
            ToggleGroupAction::Moved(2)
        );
        assert_eq!(
            group.handle_key_multi(ToggleGroupKey::Confirm, &enabled, &mut selected),
            ToggleGroupAction::SelectionChanged {
                index: 2,
                selected: true
            }
        );
        assert_eq!(selected, [true, false, true]);
    }

    #[test]
    fn dynamic_disable_active_item_moves_to_next_enabled() {
        let mut enabled = [true, true, true];
        let mut selected = Some(1);
        let mut group = ToggleGroupState::new();

        assert_eq!(group.enter(&enabled), ToggleGroupAction::Entered(0));
        assert_eq!(
            group.handle_key_single(ToggleGroupKey::ArrowNext, &enabled, &mut selected),
            ToggleGroupAction::Moved(1)
        );

        enabled[1] = false;
        assert_eq!(group.sync_enabled(&enabled), Some(2));
        assert_eq!(group.active(), Some(2));
        assert_eq!(
            group.handle_key_single(ToggleGroupKey::ArrowPrev, &enabled, &mut selected),
            ToggleGroupAction::Moved(0)
        );
    }

    #[test]
    fn all_disabled_skips_group_without_entering() {
        let enabled = [false, false, false];
        let mut selected = None;
        let mut group = ToggleGroupState::new();

        assert_eq!(
            group.handle_key_single(ToggleGroupKey::NextTab, &enabled, &mut selected),
            ToggleGroupAction::ExitedForward
        );
        assert!(!group.is_focused());
        assert_eq!(group.active(), None);

        assert_eq!(
            group.handle_key_single(ToggleGroupKey::PrevTab, &enabled, &mut selected),
            ToggleGroupAction::ExitedBackward
        );
        assert!(!group.is_focused());
    }

    #[test]
    fn forward_and_backward_navigation_enter_once_and_restore_active() {
        let enabled = [true, true, true];
        let mut selected = None;
        let mut group = ToggleGroupState::new();

        // Enter forward, move to index 2, exit forward in a single step.
        assert_eq!(
            group.handle_key_single(ToggleGroupKey::NextTab, &enabled, &mut selected),
            ToggleGroupAction::Entered(0)
        );
        assert_eq!(
            group.handle_key_single(ToggleGroupKey::End, &enabled, &mut selected),
            ToggleGroupAction::Moved(2)
        );
        assert_eq!(
            group.handle_key_single(ToggleGroupKey::NextTab, &enabled, &mut selected),
            ToggleGroupAction::ExitedForward
        );
        assert!(!group.is_focused());

        // Enter backward: restores remembered index 2, then exits backward in a single step.
        assert_eq!(
            group.handle_key_single(ToggleGroupKey::PrevTab, &enabled, &mut selected),
            ToggleGroupAction::Entered(2)
        );
        assert_eq!(
            group.handle_key_single(ToggleGroupKey::PrevTab, &enabled, &mut selected),
            ToggleGroupAction::ExitedBackward
        );
        assert!(!group.is_focused());
    }

    #[test]
    fn cancel_leaves_selection_unchanged() {
        let enabled = [true, true, true];
        let mut selected = Some(0);
        let mut group = ToggleGroupState::new();

        assert_eq!(group.enter(&enabled), ToggleGroupAction::Entered(0));
        assert_eq!(
            group.handle_key_single(ToggleGroupKey::ArrowNext, &enabled, &mut selected),
            ToggleGroupAction::Moved(1)
        );
        assert_eq!(
            group.handle_key_single(ToggleGroupKey::Cancel, &enabled, &mut selected),
            ToggleGroupAction::Cancelled
        );
        assert!(!group.is_focused());
        assert_eq!(selected, Some(0));
    }
}
