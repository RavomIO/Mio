//! Bounded parent-child navigation for multi-level action menus.
//!
//! Inspired by the W3C WAI-ARIA APG menubar pattern, this module tracks an
//! explicit bounded menu path and the active item key per open level without
//! reusing the page navigation stack.

/// Stable identifier for a menu item.
pub type MenuKey = u32;

/// Default maximum nesting depth for open menus (including the root level).
pub const DEFAULT_MAX_MENU_DEPTH: usize = 8;

/// Metadata for a single menu item supplied by the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuItem {
    /// Unique key for this item.
    pub key: MenuKey,
    /// Parent submenu trigger key, or `None` for root-level items.
    pub parent: Option<MenuKey>,
    /// Whether the item can receive focus and be activated.
    pub enabled: bool,
    /// Whether activating or stepping right opens a child submenu.
    pub has_submenu: bool,
}

impl MenuItem {
    /// Constructs an enabled leaf item.
    #[inline]
    pub const fn leaf(key: MenuKey, parent: Option<MenuKey>) -> Self {
        Self {
            key,
            parent,
            enabled: true,
            has_submenu: false,
        }
    }

    /// Constructs an enabled submenu trigger item.
    #[inline]
    pub const fn submenu(key: MenuKey, parent: Option<MenuKey>) -> Self {
        Self {
            key,
            parent,
            enabled: true,
            has_submenu: true,
        }
    }

    /// Returns a copy with the requested `enabled` state.
    #[inline]
    pub const fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

/// Active state recorded for one open menu level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuPathEntry {
    /// Trigger item in the parent level that opened this submenu (`None` at root).
    pub submenu_trigger: Option<MenuKey>,
    /// Currently active item key within this level.
    pub active: MenuKey,
}

/// Error returned when a menu navigation request cannot be fulfilled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuNavError {
    /// Cannot open a submenu because `MAX_DEPTH` has been reached.
    DepthLimitReached,
    /// The referenced active item is no longer present in the item slice.
    NotFound,
    /// The target item is disabled.
    Disabled,
    /// The target menu level contains no enabled items.
    EmptyMenu,
}

/// Result event produced by a menu navigation operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuNavEvent {
    /// No state transition occurred.
    None,
    /// Active selection moved within the current level.
    Moved { active: MenuKey, depth: usize },
    /// A child submenu was opened.
    OpenedSubmenu {
        trigger: MenuKey,
        active: MenuKey,
        depth: usize,
    },
    /// The deepest submenu was closed and focus returned to its trigger item.
    ClosedSubmenu { restored: MenuKey, depth: usize },
    /// The entire menu path was closed / cancelled.
    Cancelled,
    /// A leaf item was confirmed and the menu was closed so it triggers once.
    Activated { leaf: MenuKey },
}

/// Zero-heap, bounded multi-level menu navigation state machine.
#[derive(Debug, Clone, Copy)]
pub struct MenuNav<const MAX_DEPTH: usize = DEFAULT_MAX_MENU_DEPTH> {
    path: [Option<MenuPathEntry>; MAX_DEPTH],
    len: usize,
}

impl<const MAX_DEPTH: usize> Default for MenuNav<MAX_DEPTH> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_DEPTH: usize> MenuNav<MAX_DEPTH> {
    /// Creates an empty (closed) menu navigation state.
    #[inline]
    pub const fn new() -> Self {
        Self {
            path: [None; MAX_DEPTH],
            len: 0,
        }
    }

    /// Number of currently open menu levels (`0` when closed).
    #[inline]
    pub const fn depth(&self) -> usize {
        self.len
    }

    /// Whether at least one menu level is open.
    #[inline]
    pub const fn is_open(&self) -> bool {
        self.len > 0
    }

    /// Returns the currently active item key at the deepest open level.
    #[inline]
    pub fn active(&self) -> Option<MenuKey> {
        self.len
            .checked_sub(1)
            .and_then(|idx| self.path[idx])
            .map(|entry| entry.active)
    }

    /// Returns the active path entry at `level` (`0` = root).
    #[inline]
    pub fn entry(&self, level: usize) -> Option<MenuPathEntry> {
        if level < self.len {
            self.path[level]
        } else {
            None
        }
    }

    /// Opens the root menu level at the first enabled root item.
    pub fn open(&mut self, items: &[MenuItem]) -> Result<MenuNavEvent, MenuNavError> {
        if MAX_DEPTH == 0 {
            return Err(MenuNavError::DepthLimitReached);
        }
        let first = first_enabled_child(items, None).ok_or(MenuNavError::EmptyMenu)?;
        self.path = [None; MAX_DEPTH];
        self.path[0] = Some(MenuPathEntry {
            submenu_trigger: None,
            active: first,
        });
        self.len = 1;
        Ok(MenuNavEvent::Moved {
            active: first,
            depth: 1,
        })
    }

    /// Moves focus to the next enabled sibling in the current level (wrapping around).
    pub fn move_next(&mut self, items: &[MenuItem]) -> Result<MenuNavEvent, MenuNavError> {
        self.move_sibling(items, true)
    }

    /// Moves focus to the previous enabled sibling in the current level (wrapping around).
    pub fn move_prev(&mut self, items: &[MenuItem]) -> Result<MenuNavEvent, MenuNavError> {
        self.move_sibling(items, false)
    }

    /// Handles APG right-arrow navigation:
    /// - if the active item is a submenu trigger, opens that submenu;
    /// - otherwise at the root level, moves to the next enabled root item.
    pub fn step_right(&mut self, items: &[MenuItem]) -> Result<MenuNavEvent, MenuNavError> {
        let Some(idx) = self.len.checked_sub(1) else {
            return Err(MenuNavError::EmptyMenu);
        };
        let entry = self.path[idx].ok_or(MenuNavError::EmptyMenu)?;
        let item = find_item(items, entry.active).ok_or(MenuNavError::NotFound)?;
        if !item.enabled {
            return Err(MenuNavError::Disabled);
        }
        if item.has_submenu {
            self.open_submenu(items, entry.active)
        } else if self.len == 1 {
            self.move_next(items)
        } else {
            Ok(MenuNavEvent::None)
        }
    }

    /// Handles APG left-arrow navigation:
    /// - inside a submenu, closes one level and restores its trigger item;
    /// - at the root level, moves to the previous enabled root item.
    pub fn step_left(&mut self, items: &[MenuItem]) -> Result<MenuNavEvent, MenuNavError> {
        if self.len > 1 {
            Ok(self.back())
        } else if self.len == 1 {
            self.move_prev(items)
        } else {
            Err(MenuNavError::EmptyMenu)
        }
    }

    /// Closes exactly one level.
    ///
    /// When a submenu is open, focus returns to the trigger item in the parent
    /// level. When only the root level is open, the menu is cancelled.
    pub fn back(&mut self) -> MenuNavEvent {
        let Some(idx) = self.len.checked_sub(1) else {
            return MenuNavEvent::None;
        };
        let entry = self.path[idx];
        self.path[idx] = None;
        self.len = idx;

        if self.len == 0 {
            return MenuNavEvent::Cancelled;
        }
        let parent_idx = self.len - 1;
        if let (Some(closed), Some(parent)) = (entry, self.path[parent_idx].as_mut()) {
            if let Some(trigger) = closed.submenu_trigger {
                parent.active = trigger;
            }
            return MenuNavEvent::ClosedSubmenu {
                restored: parent.active,
                depth: self.len,
            };
        }
        MenuNavEvent::None
    }

    /// Cancels and closes all open menu levels.
    pub fn cancel(&mut self) -> MenuNavEvent {
        if self.len == 0 {
            return MenuNavEvent::None;
        }
        self.path = [None; MAX_DEPTH];
        self.len = 0;
        MenuNavEvent::Cancelled
    }

    /// Confirms the currently active item.
    ///
    /// - Submenu triggers open their child submenu (reporting
    ///   [`MenuNavError::DepthLimitReached`] when at `MAX_DEPTH`).
    /// - Leaf items close the menu path and emit [`MenuNavEvent::Activated`]
    ///   so repeated confirmation cannot fire the action twice.
    pub fn confirm(&mut self, items: &[MenuItem]) -> Result<MenuNavEvent, MenuNavError> {
        let Some(idx) = self.len.checked_sub(1) else {
            return Err(MenuNavError::EmptyMenu);
        };
        let entry = self.path[idx].ok_or(MenuNavError::EmptyMenu)?;
        let item = find_item(items, entry.active).ok_or(MenuNavError::NotFound)?;
        if !item.enabled {
            return Err(MenuNavError::Disabled);
        }
        if item.has_submenu {
            self.open_submenu(items, entry.active)
        } else {
            let leaf = entry.active;
            self.path = [None; MAX_DEPTH];
            self.len = 0;
            Ok(MenuNavEvent::Activated { leaf })
        }
    }

    /// Reconciles the open menu path after dynamic item removal or disabling.
    ///
    /// Returns `true` if the path was adjusted or closed.
    pub fn prune_missing(&mut self, items: &[MenuItem]) -> bool {
        if self.len == 0 {
            return false;
        }
        let mut changed = false;
        let mut level = 0;
        while level < self.len {
            let Some(entry) = self.path[level] else {
                self.truncate_to(level);
                return true;
            };
            if let Some(trigger) = entry.submenu_trigger {
                let valid_parent = find_item(items, trigger)
                    .is_some_and(|item| item.enabled && item.has_submenu);
                if !valid_parent {
                    self.truncate_to(level);
                    // Ensure parent level itself has a valid enabled active item.
                    if level > 0 {
                        let parent_level = level - 1;
                        if let Some(parent_entry) = self.path[parent_level].as_mut() {
                            let active_ok = find_item(items, parent_entry.active)
                                .is_some_and(|item| item.enabled && item.parent == parent_entry.submenu_trigger);
                            if !active_ok {
                                if let Some(fallback) =
                                    first_enabled_child(items, parent_entry.submenu_trigger)
                                {
                                    parent_entry.active = fallback;
                                } else {
                                    self.truncate_to(parent_level);
                                }
                            }
                        }
                    }
                    return true;
                }
            }
            let active_valid = find_item(items, entry.active)
                .is_some_and(|item| item.enabled && item.parent == entry.submenu_trigger);
            if !active_valid {
                changed = true;
                if let Some(fallback) = first_enabled_child(items, entry.submenu_trigger) {
                    self.path[level] = Some(MenuPathEntry {
                        submenu_trigger: entry.submenu_trigger,
                        active: fallback,
                    });
                    // Any deeper submenu belonged to the removed/disabled active item.
                    if level + 1 < self.len {
                        self.truncate_to(level + 1);
                    }
                    break;
                } else {
                    self.truncate_to(level);
                    break;
                }
            }
            level += 1;
        }
        changed
    }

    fn open_submenu(
        &mut self,
        items: &[MenuItem],
        trigger: MenuKey,
    ) -> Result<MenuNavEvent, MenuNavError> {
        if self.len >= MAX_DEPTH {
            return Err(MenuNavError::DepthLimitReached);
        }
        let child = first_enabled_child(items, Some(trigger)).ok_or(MenuNavError::EmptyMenu)?;
        self.path[self.len] = Some(MenuPathEntry {
            submenu_trigger: Some(trigger),
            active: child,
        });
        self.len += 1;
        Ok(MenuNavEvent::OpenedSubmenu {
            trigger,
            active: child,
            depth: self.len,
        })
    }

    fn move_sibling(
        &mut self,
        items: &[MenuItem],
        forward: bool,
    ) -> Result<MenuNavEvent, MenuNavError> {
        let Some(idx) = self.len.checked_sub(1) else {
            return Err(MenuNavError::EmptyMenu);
        };
        let entry = self.path[idx].ok_or(MenuNavError::EmptyMenu)?;
        let parent = entry.submenu_trigger;
        let current_pos = items
            .iter()
            .position(|it| it.key == entry.active && it.parent == parent)
            .ok_or(MenuNavError::NotFound)?;
        let total = items.len();
        for step in 1..=total {
            let candidate_idx = if forward {
                (current_pos + step) % total
            } else {
                (current_pos + total - step) % total
            };
            let item = items[candidate_idx];
            if item.parent == parent && item.enabled {
                self.path[idx] = Some(MenuPathEntry {
                    submenu_trigger: parent,
                    active: item.key,
                });
                return Ok(MenuNavEvent::Moved {
                    active: item.key,
                    depth: self.len,
                });
            }
        }
        Err(MenuNavError::EmptyMenu)
    }

    fn truncate_to(&mut self, new_len: usize) {
        for slot in &mut self.path[new_len..self.len] {
            *slot = None;
        }
        self.len = new_len;
    }
}

#[inline]
fn find_item(items: &[MenuItem], key: MenuKey) -> Option<&MenuItem> {
    items.iter().find(|it| it.key == key)
}

#[inline]
fn first_enabled_child(items: &[MenuItem], parent: Option<MenuKey>) -> Option<MenuKey> {
    items
        .iter()
        .find(|it| it.parent == parent && it.enabled)
        .map(|it| it.key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_three_level_menu() -> [MenuItem; 10] {
        [
            // Level 0 (root menubar)
            MenuItem::submenu(1, None),                        // File
            MenuItem::leaf(2, None).with_enabled(false),       // Edit (disabled)
            MenuItem::submenu(3, None),                        // View
            // Level 1 (File submenu)
            MenuItem::leaf(10, Some(1)).with_enabled(false),   // New (disabled)
            MenuItem::submenu(11, Some(1)),                    // Export
            MenuItem::leaf(12, Some(1)),                       // Quit
            // Level 2 (Export submenu)
            MenuItem::leaf(100, Some(11)),                     // Export PNG
            MenuItem::leaf(101, Some(11)).with_enabled(false), // Export PDF (disabled)
            MenuItem::leaf(102, Some(11)),                     // Export SVG
            // Level 1 (View submenu)
            MenuItem::leaf(30, Some(3)),                       // Zoom In
        ]
    }

    #[test]
    fn three_level_navigation_and_step_back_one_level() {
        let items = sample_three_level_menu();
        let mut nav: MenuNav<3> = MenuNav::new();

        assert_eq!(nav.open(&items), Ok(MenuNavEvent::Moved { active: 1, depth: 1 }));
        assert_eq!(nav.depth(), 1);

        // Open level 1 (skips disabled item 10 -> lands on 11).
        assert_eq!(
            nav.step_right(&items),
            Ok(MenuNavEvent::OpenedSubmenu {
                trigger: 1,
                active: 11,
                depth: 2,
            })
        );

        // Open level 2 (Export submenu -> lands on 100).
        assert_eq!(
            nav.step_right(&items),
            Ok(MenuNavEvent::OpenedSubmenu {
                trigger: 11,
                active: 100,
                depth: 3,
            })
        );

        // Move next skips disabled 101 -> lands on 102.
        assert_eq!(
            nav.move_next(&items),
            Ok(MenuNavEvent::Moved {
                active: 102,
                depth: 3,
            })
        );

        // Back closes only one level and restores trigger 11.
        assert_eq!(
            nav.back(),
            MenuNavEvent::ClosedSubmenu {
                restored: 11,
                depth: 2,
            }
        );
        assert_eq!(nav.active(), Some(11));

        // Second back restores trigger 1 at root.
        assert_eq!(
            nav.back(),
            MenuNavEvent::ClosedSubmenu {
                restored: 1,
                depth: 1,
            }
        );
        assert_eq!(nav.active(), Some(1));

        // Third back cancels root menu.
        assert_eq!(nav.back(), MenuNavEvent::Cancelled);
        assert!(!nav.is_open());
    }

    #[test]
    fn root_left_right_skips_disabled_items() {
        let items = [
            MenuItem::leaf(1, None),
            MenuItem::leaf(2, None).with_enabled(false),
            MenuItem::leaf(3, None),
        ];
        let mut nav: MenuNav<4> = MenuNav::new();
        assert_eq!(nav.open(&items), Ok(MenuNavEvent::Moved { active: 1, depth: 1 }));
        assert_eq!(
            nav.step_right(&items),
            Ok(MenuNavEvent::Moved { active: 3, depth: 1 })
        );
        assert_eq!(
            nav.step_left(&items),
            Ok(MenuNavEvent::Moved { active: 1, depth: 1 })
        );
    }

    #[test]
    fn depth_limit_is_reported() {
        let items = [
            MenuItem::submenu(1, None),
            MenuItem::submenu(2, Some(1)),
            MenuItem::leaf(3, Some(2)),
        ];
        let mut nav: MenuNav<2> = MenuNav::new();
        assert!(nav.open(&items).is_ok());
        assert!(nav.confirm(&items).is_ok());
        assert_eq!(nav.depth(), 2);
        assert_eq!(nav.confirm(&items), Err(MenuNavError::DepthLimitReached));
        assert_eq!(nav.step_right(&items), Err(MenuNavError::DepthLimitReached));
        assert_eq!(nav.depth(), 2);
    }

    #[test]
    fn confirm_leaf_triggers_once_and_closes() {
        let items = sample_three_level_menu();
        let mut nav: MenuNav<4> = MenuNav::new();
        assert!(nav.open(&items).is_ok());
        assert!(nav.confirm(&items).is_ok()); // File -> 11
        assert!(nav.confirm(&items).is_ok()); // Export -> 100
        assert_eq!(
            nav.confirm(&items),
            Ok(MenuNavEvent::Activated { leaf: 100 })
        );
        assert!(!nav.is_open());
        // Second confirm cannot double-fire.
        assert_eq!(nav.confirm(&items), Err(MenuNavError::EmptyMenu));
    }

    #[test]
    fn cancel_closes_all_levels() {
        let items = sample_three_level_menu();
        let mut nav: MenuNav<4> = MenuNav::new();
        assert!(nav.open(&items).is_ok());
        assert!(nav.step_right(&items).is_ok());
        assert!(nav.step_right(&items).is_ok());
        assert_eq!(nav.depth(), 3);
        assert_eq!(nav.cancel(), MenuNavEvent::Cancelled);
        assert_eq!(nav.depth(), 0);
        assert_eq!(nav.cancel(), MenuNavEvent::None);
    }

    #[test]
    fn prune_missing_handles_dynamic_parent_removal() {
        let items = sample_three_level_menu();
        let mut nav: MenuNav<4> = MenuNav::new();
        assert!(nav.open(&items).is_ok());
        assert!(nav.step_right(&items).is_ok()); // File -> active 11
        assert!(nav.step_right(&items).is_ok()); // Export -> active 100
        assert_eq!(nav.depth(), 3);

        // Remove parent 11 (Export) and its children; keep root 1 and sibling 12.
        let pruned = [
            MenuItem::submenu(1, None),
            MenuItem::leaf(12, Some(1)),
        ];
        assert!(nav.prune_missing(&pruned));
        assert_eq!(nav.depth(), 2);
        assert_eq!(nav.active(), Some(12));
    }
}
