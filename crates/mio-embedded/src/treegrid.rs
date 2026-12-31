//! APG-style Treegrid navigation and focus state (`#![no_std]`, zero-heap).
//!
//! Combines hierarchical tree rows with multi-column cell focus:
//! - Preserves focus by business row key (`row_key`) and column key (`col_key`)
//!   across expand, collapse, and sort operations.
//! - Implements WAI-ARIA APG Treegrid directional key policy:
//!   - Column `0` (hierarchy column): `Right` expands a collapsed parent or moves
//!     to its first child when already expanded; `Left` collapses an expanded
//!     parent or moves to its parent when collapsed or a leaf.
//!   - Data columns (`> 0`): `Left` / `Right` move between adjacent columns.
//!   - `Up` / `Down`: move between visible rows while keeping the focused column.
//!   - `Home` / `End`: jump to the first / last visible row while keeping the column.
//! - Collapsing an ancestor that hides the focused row transfers focus to that
//!   still-visible ancestor row while retaining the column key.
//! - [`TreeGrid::a11y_snapshot`] reports 1-based `level`, `expanded` state
//!   (`Some(bool)` for expandable rows, `None` for leaves), and business keys.

use core::cmp::Ordering;

/// Row descriptor stored in a [`TreeGrid`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct TreeGridRow {
    /// Stable business identifier for this row.
    pub key: u32,
    /// Parent row business key, or `None` for root rows.
    pub parent_key: Option<u32>,
    /// Whether this row can have children / is expandable.
    pub has_children: bool,
}

/// Directional / action keys supported by [`TreeGrid::handle_key`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum TreeGridKey {
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    ToggleExpand,
}

/// Accessibility snapshot for the currently focused cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct TreeGridA11y {
    /// Focused row business key.
    pub row_key: u32,
    /// Focused column business key.
    pub col_key: u32,
    /// Zero-based index of the focused column.
    pub col_index: usize,
    /// One-based ARIA tree depth (`1` = root, `2` = child, `3` = grandchild, ...).
    pub level: u8,
    /// Expansion state: `Some(true/false)` for parent rows, `None` for leaf rows.
    pub expanded: Option<bool>,
    /// Zero-based index among currently visible rows.
    pub visible_row_index: usize,
}

/// Fixed-capacity, zero-heap Treegrid state machine.
pub struct TreeGrid<const MAX_ROWS: usize, const MAX_COLS: usize> {
    rows: [TreeGridRow; MAX_ROWS],
    expanded: [bool; MAX_ROWS],
    row_count: usize,
    col_keys: [u32; MAX_COLS],
    col_count: usize,
    focused_row_key: Option<u32>,
    focused_col_key: Option<u32>,
}

impl<const MAX_ROWS: usize, const MAX_COLS: usize> Default for TreeGrid<MAX_ROWS, MAX_COLS> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_ROWS: usize, const MAX_COLS: usize> TreeGrid<MAX_ROWS, MAX_COLS> {
    /// Creates an empty treegrid.
    pub const fn new() -> Self {
        const EMPTY_ROW: TreeGridRow = TreeGridRow {
            key: 0,
            parent_key: None,
            has_children: false,
        };
        Self {
            rows: [EMPTY_ROW; MAX_ROWS],
            expanded: [false; MAX_ROWS],
            row_count: 0,
            col_keys: [0; MAX_COLS],
            col_count: 0,
            focused_row_key: None,
            focused_col_key: None,
        }
    }

    /// Configures column business keys. Preserves the focused column if it still exists.
    pub fn set_columns(&mut self, keys: &[u32]) -> bool {
        if keys.len() > MAX_COLS {
            return false;
        }
        let mut i = 0;
        while i < keys.len() {
            self.col_keys[i] = keys[i];
            i += 1;
        }
        self.col_count = keys.len();
        if self.col_count == 0 {
            self.focused_col_key = None;
        } else if let Some(col_key) = self.focused_col_key {
            if self.col_index(col_key).is_none() {
                self.focused_col_key = Some(self.col_keys[0]);
            }
        } else {
            self.focused_col_key = Some(self.col_keys[0]);
        }
        true
    }

    /// Appends a row to the treegrid. Returns `false` if full or key already exists.
    pub fn push_row(&mut self, row: TreeGridRow, is_expanded: bool) -> bool {
        if self.row_count >= MAX_ROWS || self.row_index(row.key).is_some() {
            return false;
        }
        let idx = self.row_count;
        self.rows[idx] = row;
        self.expanded[idx] = row.has_children && is_expanded;
        self.row_count += 1;
        if self.focused_row_key.is_none() && self.is_visible(row.key) {
            self.focused_row_key = Some(row.key);
        }
        true
    }

    /// Number of stored rows.
    #[inline]
    pub const fn row_count(&self) -> usize {
        self.row_count
    }

    /// Number of configured columns.
    #[inline]
    pub const fn col_count(&self) -> usize {
        self.col_count
    }

    /// Returns the currently focused `(row_key, col_key)` pair, if any.
    #[inline]
    pub const fn focused_cell(&self) -> Option<(u32, u32)> {
        match (self.focused_row_key, self.focused_col_key) {
            (Some(r), Some(c)) => Some((r, c)),
            _ => None,
        }
    }

    /// Moves focus directly to `(row_key, col_key)` when the row is visible and column exists.
    pub fn focus_cell(&mut self, row_key: u32, col_key: u32) -> bool {
        if !self.is_visible(row_key) || self.col_index(col_key).is_none() {
            return false;
        }
        self.focused_row_key = Some(row_key);
        self.focused_col_key = Some(col_key);
        true
    }

    /// Returns whether `row_key` is currently expanded.
    pub fn is_expanded(&self, row_key: u32) -> bool {
        self.row_index(row_key)
            .is_some_and(|i| self.rows[i].has_children && self.expanded[i])
    }

    /// Returns `true` when `row_key` exists and all of its ancestors are expanded.
    pub fn is_visible(&self, row_key: u32) -> bool {
        let mut current = match self.row_index(row_key) {
            Some(i) => i,
            None => return false,
        };
        let mut depth = 0usize;
        while let Some(parent_key) = self.rows[current].parent_key {
            if depth >= MAX_ROWS {
                return false;
            }
            let parent_idx = match self.row_index(parent_key) {
                Some(i) => i,
                None => return false,
            };
            if !self.expanded[parent_idx] {
                return false;
            }
            current = parent_idx;
            depth += 1;
        }
        true
    }

    /// Returns the 1-based tree depth (`1` for root rows).
    pub fn level_of(&self, row_key: u32) -> Option<u8> {
        let mut current = self.row_index(row_key)?;
        let mut level = 1u8;
        let mut steps = 0usize;
        while let Some(parent_key) = self.rows[current].parent_key {
            if steps >= MAX_ROWS {
                return None;
            }
            current = self.row_index(parent_key)?;
            level = level.saturating_add(1);
            steps += 1;
        }
        Some(level)
    }

    /// Sets the expanded state of `row_key`.
    ///
    /// If collapsing hides the currently focused row, focus moves to the
    /// nearest still-visible ancestor while preserving the focused column key.
    pub fn set_expanded(&mut self, row_key: u32, expanded: bool) -> bool {
        let idx = match self.row_index(row_key) {
            Some(i) if self.rows[i].has_children => i,
            _ => return false,
        };
        if self.expanded[idx] == expanded {
            return false;
        }
        self.expanded[idx] = expanded;
        if !expanded
            && let Some(focused) = self.focused_row_key
            && !self.is_visible(focused)
        {
            self.focused_row_key = self.nearest_visible_ancestor(focused);
        }
        true
    }

    /// Writes currently visible row keys in DFS pre-order into `out`.
    pub fn visible_rows(&self, out: &mut [u32]) -> usize {
        let mut written = 0usize;
        self.collect_children(None, out, &mut written, 0);
        written
    }

    /// Sorts sibling rows within each parent group using `cmp`.
    ///
    /// Preserves each row's `expanded` flag and keeps focus on the same
    /// business `(row_key, col_key)`.
    pub fn sort_siblings_by<F>(&mut self, mut cmp: F)
    where
        F: FnMut(&TreeGridRow, &TreeGridRow) -> Ordering,
    {
        // Stable insertion sort within each parent group (zero-heap, bounded by MAX_ROWS).
        for i in 1..self.row_count {
            let mut j = i;
            while j > 0 {
                let mut k = j;
                let mut swap_target = None;
                while k > 0 {
                    k -= 1;
                    if self.rows[k].parent_key == self.rows[j].parent_key {
                        if cmp(&self.rows[k], &self.rows[j]) == Ordering::Greater {
                            swap_target = Some(k);
                        }
                        break;
                    }
                }
                if let Some(target) = swap_target {
                    self.rows.swap(target, j);
                    self.expanded.swap(target, j);
                    j = target;
                } else {
                    break;
                }
            }
        }
    }

    /// Handles a directional or expand/collapse key per APG Treegrid semantics.
    pub fn handle_key(&mut self, key: TreeGridKey) -> bool {
        let (row_key, col_key) = match self.focused_cell() {
            Some(pair) => pair,
            None => return false,
        };
        let col_idx = match self.col_index(col_key) {
            Some(i) => i,
            None => return false,
        };
        let row_idx = match self.row_index(row_key) {
            Some(i) => i,
            None => return false,
        };

        match key {
            TreeGridKey::ToggleExpand => {
                if self.rows[row_idx].has_children {
                    self.set_expanded(row_key, !self.expanded[row_idx])
                } else {
                    false
                }
            }
            TreeGridKey::Up | TreeGridKey::Down | TreeGridKey::Home | TreeGridKey::End => {
                let mut visible = [0u32; MAX_ROWS];
                let count = self.visible_rows(&mut visible);
                if count == 0 {
                    return false;
                }
                let pos = match visible[..count].iter().position(|&k| k == row_key) {
                    Some(p) => p,
                    None => return false,
                };
                let next_pos = match key {
                    TreeGridKey::Up => pos.saturating_sub(1),
                    TreeGridKey::Down => (pos + 1).min(count - 1),
                    TreeGridKey::Home => 0,
                    TreeGridKey::End => count - 1,
                    _ => pos,
                };
                if next_pos == pos {
                    false
                } else {
                    self.focused_row_key = Some(visible[next_pos]);
                    true
                }
            }
            TreeGridKey::Right => {
                if col_idx == 0 {
                    if self.rows[row_idx].has_children {
                        if !self.expanded[row_idx] {
                            return self.set_expanded(row_key, true);
                        }
                        if let Some(child_key) = self.first_child_of(row_key) {
                            self.focused_row_key = Some(child_key);
                            return true;
                        }
                    }
                    // Leaf or expanded parent without children: advance to first data column.
                    if self.col_count > 1 {
                        self.focused_col_key = Some(self.col_keys[1]);
                        return true;
                    }
                    false
                } else if col_idx + 1 < self.col_count {
                    self.focused_col_key = Some(self.col_keys[col_idx + 1]);
                    true
                } else {
                    false
                }
            }
            TreeGridKey::Left => {
                if col_idx == 0 {
                    if self.rows[row_idx].has_children && self.expanded[row_idx] {
                        return self.set_expanded(row_key, false);
                    }
                    if let Some(parent_key) = self.rows[row_idx].parent_key
                        && self.is_visible(parent_key)
                    {
                        self.focused_row_key = Some(parent_key);
                        return true;
                    }
                    false
                } else {
                    self.focused_col_key = Some(self.col_keys[col_idx - 1]);
                    true
                }
            }
        }
    }

    /// Returns an accessibility snapshot for the currently focused cell.
    pub fn a11y_snapshot(&self) -> Option<TreeGridA11y> {
        let (row_key, col_key) = self.focused_cell()?;
        let row_idx = self.row_index(row_key)?;
        let col_index = self.col_index(col_key)?;
        let level = self.level_of(row_key)?;
        let mut visible = [0u32; MAX_ROWS];
        let count = self.visible_rows(&mut visible);
        let visible_row_index = visible[..count].iter().position(|&k| k == row_key)?;
        let expanded = self.rows[row_idx]
            .has_children
            .then_some(self.expanded[row_idx]);
        Some(TreeGridA11y {
            row_key,
            col_key,
            col_index,
            level,
            expanded,
            visible_row_index,
        })
    }

    fn row_index(&self, key: u32) -> Option<usize> {
        self.rows[..self.row_count].iter().position(|r| r.key == key)
    }

    fn col_index(&self, key: u32) -> Option<usize> {
        self.col_keys[..self.col_count].iter().position(|&k| k == key)
    }

    fn first_child_of(&self, parent_key: u32) -> Option<u32> {
        self.rows[..self.row_count]
            .iter()
            .find(|r| r.parent_key == Some(parent_key))
            .map(|r| r.key)
    }

    fn nearest_visible_ancestor(&self, row_key: u32) -> Option<u32> {
        let mut current = self.row_index(row_key)?;
        let mut steps = 0usize;
        while let Some(parent_key) = self.rows[current].parent_key {
            if steps >= MAX_ROWS {
                return None;
            }
            if self.is_visible(parent_key) {
                return Some(parent_key);
            }
            current = self.row_index(parent_key)?;
            steps += 1;
        }
        None
    }

    fn collect_children(
        &self,
        parent_key: Option<u32>,
        out: &mut [u32],
        written: &mut usize,
        depth: usize,
    ) {
        if depth >= MAX_ROWS || *written >= out.len() {
            return;
        }
        for i in 0..self.row_count {
            if self.rows[i].parent_key == parent_key {
                if *written >= out.len() {
                    return;
                }
                out[*written] = self.rows[i].key;
                *written += 1;
                if self.rows[i].has_children && self.expanded[i] {
                    self.collect_children(Some(self.rows[i].key), out, written, depth + 1);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COL_NAME: u32 = 10;
    const COL_VAL: u32 = 20;
    const COL_UNIT: u32 = 30;

    fn make_device_tree() -> TreeGrid<8, 3> {
        let mut tg = TreeGrid::<8, 3>::new();
        assert!(tg.set_columns(&[COL_NAME, COL_VAL, COL_UNIT]));
        // Level 1: Group A (key 100)
        assert!(tg.push_row(
            TreeGridRow {
                key: 100,
                parent_key: None,
                has_children: true,
            },
            true
        ));
        // Level 2: Device A2 (key 202), Device A1 (key 201) — intentionally unsorted
        assert!(tg.push_row(
            TreeGridRow {
                key: 202,
                parent_key: Some(100),
                has_children: true,
            },
            true
        ));
        // Level 3: Channel A2-1 (key 301)
        assert!(tg.push_row(
            TreeGridRow {
                key: 301,
                parent_key: Some(202),
                has_children: false,
            },
            false
        ));
        assert!(tg.push_row(
            TreeGridRow {
                key: 201,
                parent_key: Some(100),
                has_children: false,
            },
            false
        ));
        // Level 1: Group B (key 101)
        assert!(tg.push_row(
            TreeGridRow {
                key: 101,
                parent_key: None,
                has_children: false,
            },
            false
        ));
        tg
    }

    #[test]
    fn three_level_navigation_and_a11y() {
        let mut tg = make_device_tree();
        assert_eq!(tg.focused_cell(), Some((100, COL_NAME)));
        assert_eq!(
            tg.a11y_snapshot(),
            Some(TreeGridA11y {
                row_key: 100,
                col_key: COL_NAME,
                col_index: 0,
                level: 1,
                expanded: Some(true),
                visible_row_index: 0,
            })
        );

        // Right on expanded parent (col 0) enters first child (202).
        assert!(tg.handle_key(TreeGridKey::Right));
        assert_eq!(tg.focused_cell(), Some((202, COL_NAME)));
        assert_eq!(tg.a11y_snapshot().unwrap().level, 2);

        // Right again enters grandchild (301).
        assert!(tg.handle_key(TreeGridKey::Right));
        assert_eq!(tg.focused_cell(), Some((301, COL_NAME)));
        let snap = tg.a11y_snapshot().unwrap();
        assert_eq!(snap.level, 3);
        assert_eq!(snap.expanded, None);

        // Right on leaf (col 0) moves to data column COL_VAL, then COL_UNIT.
        assert!(tg.handle_key(TreeGridKey::Right));
        assert_eq!(tg.focused_cell(), Some((301, COL_VAL)));
        assert!(tg.handle_key(TreeGridKey::Right));
        assert_eq!(tg.focused_cell(), Some((301, COL_UNIT)));
        assert!(!tg.handle_key(TreeGridKey::Right));

        // Up/Down on data column preserve column key.
        assert!(tg.handle_key(TreeGridKey::Up));
        assert_eq!(tg.focused_cell(), Some((202, COL_UNIT)));
        assert!(tg.handle_key(TreeGridKey::End));
        assert_eq!(tg.focused_cell(), Some((101, COL_UNIT)));
        assert!(tg.handle_key(TreeGridKey::Home));
        assert_eq!(tg.focused_cell(), Some((100, COL_UNIT)));
    }

    #[test]
    fn collapse_ancestor_moves_hidden_focus_to_visible_parent() {
        let mut tg = make_device_tree();
        assert!(tg.focus_cell(301, COL_VAL));
        assert!(tg.set_expanded(100, false));
        // Focused grandchild 301 is hidden; focus transfers to visible ancestor 100 keeping COL_VAL.
        assert_eq!(tg.focused_cell(), Some((100, COL_VAL)));
        let snap = tg.a11y_snapshot().unwrap();
        assert_eq!(snap.level, 1);
        assert_eq!(snap.expanded, Some(false));
    }

    #[test]
    fn sort_siblings_preserves_focus_by_business_keys() {
        let mut tg = make_device_tree();
        assert!(tg.focus_cell(201, COL_VAL));
        tg.sort_siblings_by(|a, b| a.key.cmp(&b.key));
        assert_eq!(tg.focused_cell(), Some((201, COL_VAL)));

        let mut visible = [0u32; 8];
        let n = tg.visible_rows(&mut visible);
        assert_eq!(&visible[..n], &[100, 201, 202, 301, 101]);
        assert_eq!(tg.a11y_snapshot().unwrap().visible_row_index, 1);
    }

    #[test]
    fn left_on_col0_collapses_then_moves_to_parent() {
        let mut tg = make_device_tree();
        assert!(tg.focus_cell(202, COL_NAME));
        assert!(tg.handle_key(TreeGridKey::Left));
        assert!(!tg.is_expanded(202));
        assert_eq!(tg.focused_cell(), Some((202, COL_NAME)));
        assert!(tg.handle_key(TreeGridKey::Left));
        assert_eq!(tg.focused_cell(), Some((100, COL_NAME)));
    }
}
