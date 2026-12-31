//! APG-style grid cell navigation vs. internal edit mode state machine.
//!
//! Strictly `#![no_std]` and zero-heap. A single host entry point
//! ([`GridEditor::handle_event`]) routes keyboard and encoder events according to
//! the current [`GridMode`]:
//!
//! - In [`GridMode::Navigate`], directional keys and encoder steps move the
//!   focused cell `(row, col)` without modifying any value.
//! - In [`GridMode::Edit`], directional keys and encoder steps only emit value
//!   adjustments for the active `(row_key, col)` and never move focus.
//! - Exiting edit mode (commit or cancel) restores focus by stable `row_key`,
//!   so sorting or deleting rows never writes to the wrong row.

/// Interaction mode of a data grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum GridMode {
    /// Moving focus between cells.
    #[default]
    Navigate,
    /// Editing a single cell identified by its stable row key and column index.
    Edit,
}

/// Host input events for keyboard and rotary encoder control.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum GridEvent {
    /// Directional up key (previous row in Navigate, +1 step in Edit).
    Up,
    /// Directional down key (next row in Navigate, -1 step in Edit).
    Down,
    /// Directional left key (previous col in Navigate, -1 step in Edit).
    Left,
    /// Directional right key (next col in Navigate, +1 step in Edit).
    Right,
    /// Rotary encoder detent delta (positive = forward/increment, negative = backward/decrement).
    Encoder(i32),
    /// Confirm / Enter / encoder press.
    Confirm,
    /// Cancel / Escape / Back.
    Cancel,
}

/// Single deterministic outcome produced by [`GridEditor::handle_event`].
///
/// Each directional event produces strictly one behavior: either focus
/// movement ([`GridOutcome::Moved`]) in [`GridMode::Navigate`], or a value
/// adjustment ([`GridOutcome::Adjusted`]) in [`GridMode::Edit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum GridOutcome<K> {
    /// Event was ignored (e.g. empty table, at boundary, or Cancel in Navigate mode).
    None,
    /// Focus moved to a new cell `(row, col)` with stable key `row_key`.
    Moved { row_key: K, row: usize, col: usize },
    /// Entered internal edit mode for `(row_key, col)`.
    EnteredEdit { row_key: K, row: usize, col: usize },
    /// Adjusted the value of the active cell by `delta` while staying in edit mode.
    Adjusted { row_key: K, col: usize, delta: i32 },
    /// Confirmed edit and returned to Navigate mode, restoring focus by `row_key`.
    Committed { row_key: K, row: usize, col: usize },
    /// Cancelled edit (by user or because the edited row was deleted) and returned to Navigate mode.
    Cancelled {
        row_key: K,
        row: Option<usize>,
        col: usize,
    },
}

/// Stateful controller separating grid cell navigation from internal cell editing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridEditor<K: Copy + Eq> {
    mode: GridMode,
    focus_row: usize,
    focus_col: usize,
    focus_key: Option<K>,
    edit_key: Option<K>,
    edit_col: usize,
    col_count: usize,
}

impl<K: Copy + Eq> GridEditor<K> {
    /// Creates a new grid editor starting in [`GridMode::Navigate`].
    pub const fn new(col_count: usize) -> Self {
        Self {
            mode: GridMode::Navigate,
            focus_row: 0,
            focus_col: 0,
            focus_key: None,
            edit_key: None,
            edit_col: 0,
            col_count,
        }
    }

    /// Current interaction mode.
    #[inline]
    pub const fn mode(&self) -> GridMode {
        self.mode
    }

    /// Current focused column index.
    #[inline]
    pub const fn focus_col(&self) -> usize {
        self.focus_col
    }

    /// Current focused row index (best effort; synced against `row_keys`).
    #[inline]
    pub const fn focus_row(&self) -> usize {
        self.focus_row
    }

    /// Stable key of the currently focused row, if any.
    #[inline]
    pub const fn focus_key(&self) -> Option<K> {
        self.focus_key
    }

    /// Stable key and column of the cell currently being edited, if in [`GridMode::Edit`].
    #[inline]
    pub const fn editing_cell(&self) -> Option<(K, usize)> {
        match (self.mode, self.edit_key) {
            (GridMode::Edit, Some(k)) => Some((k, self.edit_col)),
            _ => None,
        }
    }

    /// Synchronizes internal row indices after external sorting, filtering, or deletion.
    ///
    /// If the currently edited row was deleted, returns `Some(GridOutcome::Cancelled { .. })`
    /// and transitions back to [`GridMode::Navigate`].
    pub fn sync_rows(&mut self, row_keys: &[K]) -> Option<GridOutcome<K>> {
        if row_keys.is_empty() {
            let cancelled = self.cancel_active_edit(None);
            self.focus_row = 0;
            self.focus_key = None;
            return cancelled;
        }

        if self.col_count > 0 && self.focus_col >= self.col_count {
            self.focus_col = self.col_count - 1;
        }

        // Restore focus by stable key if still present; otherwise clamp index.
        if let Some(fk) = self.focus_key {
            if let Some(pos) = find_key(row_keys, fk) {
                self.focus_row = pos;
            } else {
                self.focus_row = self.focus_row.min(row_keys.len() - 1);
                self.focus_key = Some(row_keys[self.focus_row]);
            }
        } else {
            self.focus_row = self.focus_row.min(row_keys.len() - 1);
            self.focus_key = Some(row_keys[self.focus_row]);
        }

        // If editing, verify the edited row key still exists.
        if self.mode == GridMode::Edit
            && let Some(ek) = self.edit_key
        {
            if let Some(pos) = find_key(row_keys, ek) {
                self.focus_row = pos;
                self.focus_key = Some(ek);
                self.focus_col = self.edit_col.min(self.col_count.saturating_sub(1));
            } else {
                let fallback = Some(self.focus_row.min(row_keys.len() - 1));
                return self.cancel_active_edit(fallback);
            }
        }

        None
    }

    /// Single host entry point for handling keyboard and encoder input against the current `row_keys`.
    pub fn handle_event(&mut self, event: GridEvent, row_keys: &[K]) -> GridOutcome<K> {
        // Always reconcile row keys first so sorting/deletion never targets a stale row.
        if let Some(cancelled) = self.sync_rows(row_keys) {
            return cancelled;
        }

        if row_keys.is_empty() || self.col_count == 0 {
            return GridOutcome::None;
        }

        match self.mode {
            GridMode::Navigate => self.handle_navigate(event, row_keys),
            GridMode::Edit => self.handle_edit(event, row_keys),
        }
    }

    fn handle_navigate(&mut self, event: GridEvent, row_keys: &[K]) -> GridOutcome<K> {
        let max_row = row_keys.len() - 1;
        let max_col = self.col_count - 1;

        match event {
            GridEvent::Up => {
                if self.focus_row == 0 {
                    return GridOutcome::None;
                }
                self.focus_row -= 1;
                let key = row_keys[self.focus_row];
                self.focus_key = Some(key);
                GridOutcome::Moved {
                    row_key: key,
                    row: self.focus_row,
                    col: self.focus_col,
                }
            }
            GridEvent::Down => {
                if self.focus_row >= max_row {
                    return GridOutcome::None;
                }
                self.focus_row += 1;
                let key = row_keys[self.focus_row];
                self.focus_key = Some(key);
                GridOutcome::Moved {
                    row_key: key,
                    row: self.focus_row,
                    col: self.focus_col,
                }
            }
            GridEvent::Left => {
                if self.focus_col == 0 {
                    return GridOutcome::None;
                }
                self.focus_col -= 1;
                let key = row_keys[self.focus_row];
                self.focus_key = Some(key);
                GridOutcome::Moved {
                    row_key: key,
                    row: self.focus_row,
                    col: self.focus_col,
                }
            }
            GridEvent::Right => {
                if self.focus_col >= max_col {
                    return GridOutcome::None;
                }
                self.focus_col += 1;
                let key = row_keys[self.focus_row];
                self.focus_key = Some(key);
                GridOutcome::Moved {
                    row_key: key,
                    row: self.focus_row,
                    col: self.focus_col,
                }
            }
            GridEvent::Encoder(delta) => {
                if delta == 0 {
                    return GridOutcome::None;
                }
                let total = row_keys.len() * self.col_count;
                let flat = self.focus_row * self.col_count + self.focus_col;
                let next = (flat as i64 + delta as i64).clamp(0, (total - 1) as i64) as usize;
                if next == flat {
                    return GridOutcome::None;
                }
                self.focus_row = next / self.col_count;
                self.focus_col = next % self.col_count;
                let key = row_keys[self.focus_row];
                self.focus_key = Some(key);
                GridOutcome::Moved {
                    row_key: key,
                    row: self.focus_row,
                    col: self.focus_col,
                }
            }
            GridEvent::Confirm => {
                let key = row_keys[self.focus_row];
                self.focus_key = Some(key);
                self.edit_key = Some(key);
                self.edit_col = self.focus_col;
                self.mode = GridMode::Edit;
                GridOutcome::EnteredEdit {
                    row_key: key,
                    row: self.focus_row,
                    col: self.edit_col,
                }
            }
            GridEvent::Cancel => GridOutcome::None,
        }
    }

    fn handle_edit(&mut self, event: GridEvent, row_keys: &[K]) -> GridOutcome<K> {
        let Some(edit_key) = self.edit_key else {
            self.mode = GridMode::Navigate;
            return GridOutcome::None;
        };
        let row = find_key(row_keys, edit_key);

        match event {
            GridEvent::Up | GridEvent::Right => GridOutcome::Adjusted {
                row_key: edit_key,
                col: self.edit_col,
                delta: 1,
            },
            GridEvent::Down | GridEvent::Left => GridOutcome::Adjusted {
                row_key: edit_key,
                col: self.edit_col,
                delta: -1,
            },
            GridEvent::Encoder(delta) => {
                if delta == 0 {
                    GridOutcome::None
                } else {
                    GridOutcome::Adjusted {
                        row_key: edit_key,
                        col: self.edit_col,
                        delta,
                    }
                }
            }
            GridEvent::Confirm => {
                self.mode = GridMode::Navigate;
                self.edit_key = None;
                let restored_row = row.unwrap_or(0);
                self.focus_row = restored_row;
                self.focus_key = Some(edit_key);
                self.focus_col = self.edit_col;
                GridOutcome::Committed {
                    row_key: edit_key,
                    row: restored_row,
                    col: self.edit_col,
                }
            }
            GridEvent::Cancel => {
                self.mode = GridMode::Navigate;
                self.edit_key = None;
                if let Some(restored_row) = row {
                    self.focus_row = restored_row;
                    self.focus_key = Some(edit_key);
                    self.focus_col = self.edit_col;
                }
                GridOutcome::Cancelled {
                    row_key: edit_key,
                    row,
                    col: self.edit_col,
                }
            }
        }
    }

    fn cancel_active_edit(&mut self, fallback_row: Option<usize>) -> Option<GridOutcome<K>> {
        if self.mode != GridMode::Edit {
            return None;
        }
        let key = self.edit_key.take();
        let col = self.edit_col;
        self.mode = GridMode::Navigate;
        key.map(|row_key| GridOutcome::Cancelled {
            row_key,
            row: fallback_row,
            col,
        })
    }
}

#[inline]
fn find_key<K: Copy + Eq>(row_keys: &[K], target: K) -> Option<usize> {
    row_keys.iter().position(|&k| k == target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigate_then_edit_adjust_commit_with_keyboard_and_encoder() {
        let rows = [10u32, 20, 30];
        let mut grid = GridEditor::new(3);

        // Navigate with directional keys.
        assert_eq!(
            grid.handle_event(GridEvent::Down, &rows),
            GridOutcome::Moved {
                row_key: 20,
                row: 1,
                col: 0
            }
        );
        assert_eq!(
            grid.handle_event(GridEvent::Right, &rows),
            GridOutcome::Moved {
                row_key: 20,
                row: 1,
                col: 1
            }
        );

        // Navigate with encoder.
        assert_eq!(
            grid.handle_event(GridEvent::Encoder(2), &rows),
            GridOutcome::Moved {
                row_key: 30,
                row: 2,
                col: 0
            }
        );

        // Enter edit mode.
        assert_eq!(
            grid.handle_event(GridEvent::Confirm, &rows),
            GridOutcome::EnteredEdit {
                row_key: 30,
                row: 2,
                col: 0
            }
        );
        assert_eq!(grid.mode(), GridMode::Edit);

        // Directional keys ONLY adjust value; focus stays on (row=2, key=30, col=0).
        assert_eq!(
            grid.handle_event(GridEvent::Up, &rows),
            GridOutcome::Adjusted {
                row_key: 30,
                col: 0,
                delta: 1
            }
        );
        assert_eq!(
            grid.handle_event(GridEvent::Encoder(-3), &rows),
            GridOutcome::Adjusted {
                row_key: 30,
                col: 0,
                delta: -3
            }
        );
        assert_eq!(grid.focus_row(), 2);
        assert_eq!(grid.focus_col(), 0);
        assert_eq!(grid.focus_key(), Some(30));

        // Confirm commits and returns to Navigate.
        assert_eq!(
            grid.handle_event(GridEvent::Confirm, &rows),
            GridOutcome::Committed {
                row_key: 30,
                row: 2,
                col: 0
            }
        );
        assert_eq!(grid.mode(), GridMode::Navigate);
    }

    #[test]
    fn sorting_while_editing_restores_focus_by_row_key() {
        let initial = [1u32, 2, 3];
        let mut grid = GridEditor::new(2);

        // Move to row key 2 (index 1), col 1, and enter edit mode.
        let _ = grid.handle_event(GridEvent::Down, &initial);
        let _ = grid.handle_event(GridEvent::Right, &initial);
        let _ = grid.handle_event(GridEvent::Confirm, &initial);
        assert_eq!(grid.editing_cell(), Some((2, 1)));

        // Rows are sorted so key 2 moves to index 0.
        let sorted = [2u32, 3, 1];
        assert_eq!(
            grid.handle_event(GridEvent::Up, &sorted),
            GridOutcome::Adjusted {
                row_key: 2,
                col: 1,
                delta: 1
            }
        );
        assert_eq!(grid.focus_row(), 0);
        assert_eq!(grid.focus_key(), Some(2));

        // Commit restores focus to index 0 (key 2), not stale index 1 (key 3).
        assert_eq!(
            grid.handle_event(GridEvent::Confirm, &sorted),
            GridOutcome::Committed {
                row_key: 2,
                row: 0,
                col: 1
            }
        );
        assert_eq!(grid.focus_row(), 0);
        assert_eq!(grid.focus_key(), Some(2));
    }

    #[test]
    fn deleting_editing_row_cancels_edit_without_writing_other_row() {
        let initial = [100u32, 200, 300];
        let mut grid = GridEditor::new(2);

        let _ = grid.handle_event(GridEvent::Down, &initial); // key 200
        let _ = grid.handle_event(GridEvent::Confirm, &initial);
        assert_eq!(grid.editing_cell(), Some((200, 0)));

        // Delete row key 200 while editing.
        let after_delete = [100u32, 300];
        assert_eq!(
            grid.handle_event(GridEvent::Confirm, &after_delete),
            GridOutcome::Cancelled {
                row_key: 200,
                row: Some(1),
                col: 0
            }
        );
        assert_eq!(grid.mode(), GridMode::Navigate);
        assert_eq!(grid.editing_cell(), None);
        assert_eq!(grid.focus_key(), Some(300));
    }

    #[test]
    fn cancel_in_edit_mode_restores_focus_and_returns_to_navigate() {
        let rows = [7u32, 8, 9];
        let mut grid = GridEditor::new(2);

        let _ = grid.handle_event(GridEvent::Down, &rows);
        let _ = grid.handle_event(GridEvent::Confirm, &rows);
        assert_eq!(
            grid.handle_event(GridEvent::Cancel, &rows),
            GridOutcome::Cancelled {
                row_key: 8,
                row: Some(1),
                col: 0
            }
        );
        assert_eq!(grid.mode(), GridMode::Navigate);
        assert_eq!(grid.focus_key(), Some(8));
        assert_eq!(grid.handle_event(GridEvent::Cancel, &rows), GridOutcome::None);
    }
}
