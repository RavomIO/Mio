//! Touch text selection handles and in-place edit menu controller.
//!
//! Strictly `#![no_std]`, zero-heap, and zero-`unsafe`. Distinguishes the
//! visible teardrop/knob handle geometry from a wider touch grab target,
//! normalizes crossed start/end drags, clamps menu placement to the viewport,
//! hides the edit menu while dragging, and preserves selection/focus when a
//! menu button is pressed. All UTF-8 byte offsets are snapped to valid
//! character boundaries so multi-byte characters are never split.

use crate::IRect;

/// Maximum number of host-declared actions shown in the in-place edit menu.
pub const MAX_EDIT_ACTIONS: usize = 5;

/// Built-in edit menu actions a host may declare as supported.
///
/// Embedded devices do not need a system clipboard; hosts only enable the
/// actions they can actually fulfill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum EditAction {
    Cut,
    Copy,
    Paste,
    SelectAll,
    Delete,
}

/// Bitmask of edit menu actions supported by the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct EditMenuCaps {
    bits: u8,
}

impl EditMenuCaps {
    pub const NONE: Self = Self { bits: 0 };
    pub const CUT: u8 = 1 << 0;
    pub const COPY: u8 = 1 << 1;
    pub const PASTE: u8 = 1 << 2;
    pub const SELECT_ALL: u8 = 1 << 3;
    pub const DELETE: u8 = 1 << 4;

    /// Returns a capability set with all built-in actions enabled.
    #[inline]
    pub const fn all() -> Self {
        Self {
            bits: Self::CUT | Self::COPY | Self::PASTE | Self::SELECT_ALL | Self::DELETE,
        }
    }

    /// Creates a capability set from raw bit flags.
    #[inline]
    pub const fn from_bits(bits: u8) -> Self {
        Self {
            bits: bits & (Self::CUT | Self::COPY | Self::PASTE | Self::SELECT_ALL | Self::DELETE),
        }
    }

    /// Enables or disables a specific action.
    #[inline]
    pub const fn with(self, action: EditAction, enabled: bool) -> Self {
        let mask = action_bit(action);
        let bits = if enabled {
            self.bits | mask
        } else {
            self.bits & !mask
        };
        Self { bits }
    }

    /// Returns `true` if `action` is enabled by the host.
    #[inline]
    pub const fn supports(self, action: EditAction) -> bool {
        (self.bits & action_bit(action)) != 0
    }

    /// Writes enabled actions into `out` in canonical order and returns the count.
    pub fn collect_into(self, out: &mut [EditAction; MAX_EDIT_ACTIONS]) -> usize {
        const ORDER: [EditAction; MAX_EDIT_ACTIONS] = [
            EditAction::Cut,
            EditAction::Copy,
            EditAction::Paste,
            EditAction::SelectAll,
            EditAction::Delete,
        ];
        let mut n = 0;
        let mut i = 0;
        while i < ORDER.len() {
            if self.supports(ORDER[i]) {
                out[n] = ORDER[i];
                n += 1;
            }
            i += 1;
        }
        n
    }
}

#[inline]
const fn action_bit(action: EditAction) -> u8 {
    match action {
        EditAction::Cut => EditMenuCaps::CUT,
        EditAction::Copy => EditMenuCaps::COPY,
        EditAction::Paste => EditMenuCaps::PASTE,
        EditAction::SelectAll => EditMenuCaps::SELECT_ALL,
        EditAction::Delete => EditMenuCaps::DELETE,
    }
}

/// Which selection handle is currently being dragged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ActiveHandle {
    Start,
    End,
}

/// Normalized byte range inside a UTF-8 buffer (`start <= end <= text.len()`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct SelectionRange {
    pub start: usize,
    pub end: usize,
}

impl SelectionRange {
    /// Returns `true` when the selection is empty (`start == end`).
    #[inline]
    pub const fn is_empty(self) -> bool {
        self.start == self.end
    }

    /// Creates a selection range snapped to valid UTF-8 character boundaries
    /// and normalized so `start <= end`.
    pub fn normalized(text: &str, a: usize, b: usize) -> Self {
        let sa = snap_to_char_boundary(text, a);
        let sb = snap_to_char_boundary(text, b);
        if sa <= sb {
            Self { start: sa, end: sb }
        } else {
            Self { start: sb, end: sa }
        }
    }
}

/// Snaps an arbitrary byte index backward to the nearest valid UTF-8 character
/// boundary within `text` (`0..=text.len()`).
#[inline]
pub fn snap_to_char_boundary(text: &str, idx: usize) -> usize {
    let mut i = idx.min(text.len());
    while i > 0 && !text.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// Visual vs. touch-grab geometry for a single selection handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct HandleGeometry {
    /// Anchor point at the bottom of the caret line.
    pub anchor_x: i32,
    pub anchor_y: i32,
    /// Tight visible knob rectangle for rendering.
    pub visual: IRect,
    /// Expanded hit rectangle for reliable touch grabbing.
    pub hit: IRect,
}

impl HandleGeometry {
    /// Computes handle geometry around the caret bottom anchor `(anchor_x, anchor_y)`.
    pub const fn from_anchor(
        anchor_x: i32,
        anchor_y: i32,
        visual_radius: i32,
        hit_pad: i32,
    ) -> Self {
        let vr = if visual_radius < 1 { 1 } else { visual_radius };
        let hp = if hit_pad < 0 { 0 } else { hit_pad };
        let visual = IRect::new(
            anchor_x.saturating_sub(vr),
            anchor_y,
            vr.saturating_mul(2),
            vr.saturating_mul(2),
        );
        let hit = IRect::new(
            visual.x0.saturating_sub(hp),
            visual.y0.saturating_sub(hp),
            visual.width().saturating_add(hp.saturating_mul(2)),
            visual.height().saturating_add(hp.saturating_mul(2)),
        );
        Self {
            anchor_x,
            anchor_y,
            visual,
            hit,
        }
    }
}

/// Styling / sizing parameters for selection handles and the edit menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct TouchSelectConfig {
    pub handle_visual_radius: i32,
    pub handle_hit_pad: i32,
    pub menu_item_width: i32,
    pub menu_height: i32,
    pub menu_gap: i32,
}

impl Default for TouchSelectConfig {
    fn default() -> Self {
        Self {
            handle_visual_radius: 6,
            handle_hit_pad: 12,
            menu_item_width: 48,
            menu_height: 28,
            menu_gap: 6,
        }
    }
}

/// Outcome of routing a pointer/touch event through [`TouchSelectionState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum TouchSelectEvent {
    /// Event was not consumed by selection handles or the edit menu.
    Ignored,
    /// Started dragging a selection handle (menu is now hidden).
    DragStarted(ActiveHandle),
    /// Selection range updated during a drag.
    RangeChanged(SelectionRange),
    /// Drag ended; menu is repositioned and shown again.
    DragEnded(SelectionRange),
    /// User tapped a menu action while preserving input focus and selection.
    MenuAction(EditAction),
    /// User tapped outside handles, menu, and editor; selection was cleared.
    Dismissed,
}

/// Zero-heap state machine for touch selection handles and in-place edit menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct TouchSelectionState {
    pub range: SelectionRange,
    pub active: bool,
    pub dragging: Option<ActiveHandle>,
    pub menu_visible: bool,
    pub menu_rect: IRect,
    pub start_handle: HandleGeometry,
    pub end_handle: HandleGeometry,
    pub caps: EditMenuCaps,
    pub config: TouchSelectConfig,
}

impl Default for TouchSelectionState {
    fn default() -> Self {
        Self::new(EditMenuCaps::NONE, TouchSelectConfig::default())
    }
}

impl TouchSelectionState {
    /// Creates an inactive selection controller with host-declared menu capabilities.
    pub const fn new(caps: EditMenuCaps, config: TouchSelectConfig) -> Self {
        let zero = HandleGeometry::from_anchor(0, 0, config.handle_visual_radius, config.handle_hit_pad);
        Self {
            range: SelectionRange { start: 0, end: 0 },
            active: false,
            dragging: None,
            menu_visible: false,
            menu_rect: IRect::EMPTY,
            start_handle: zero,
            end_handle: zero,
            caps,
            config,
        }
    }

    /// Activates selection over `a..b` in `text`, computes handle geometry, and
    /// positions the edit menu within `viewport`.
    pub fn set_selection(
        &mut self,
        text: &str,
        a: usize,
        b: usize,
        start_anchor: (i32, i32),
        end_anchor: (i32, i32),
        viewport: IRect,
    ) {
        self.range = SelectionRange::normalized(text, a, b);
        self.active = !self.range.is_empty();
        self.dragging = None;
        self.update_handles(start_anchor, end_anchor);
        if self.active {
            self.reposition_menu(viewport);
            self.menu_visible = !self.menu_rect.is_empty();
        } else {
            self.menu_visible = false;
            self.menu_rect = IRect::EMPTY;
        }
    }

    /// Clears the selection and hides both handles and the edit menu.
    pub fn clear(&mut self) {
        self.range = SelectionRange::default();
        self.active = false;
        self.dragging = None;
        self.menu_visible = false;
        self.menu_rect = IRect::EMPTY;
    }

    /// Updates handle geometries from caret bottom anchors.
    pub fn update_handles(&mut self, start_anchor: (i32, i32), end_anchor: (i32, i32)) {
        self.start_handle = HandleGeometry::from_anchor(
            start_anchor.0,
            start_anchor.1,
            self.config.handle_visual_radius,
            self.config.handle_hit_pad,
        );
        self.end_handle = HandleGeometry::from_anchor(
            end_anchor.0,
            end_anchor.1,
            self.config.handle_visual_radius,
            self.config.handle_hit_pad,
        );
    }

    /// Positions the edit menu centered above the selection, falling back below
    /// if there is no room above, and clamping horizontally/vertically to `viewport`.
    pub fn reposition_menu(&mut self, viewport: IRect) {
        let mut actions = [EditAction::Copy; MAX_EDIT_ACTIONS];
        let count = self.caps.collect_into(&mut actions);
        if !self.active || count == 0 || viewport.is_empty() {
            self.menu_rect = IRect::EMPTY;
            return;
        }
        let width = self.config.menu_item_width.saturating_mul(count as i32);
        let height = self.config.menu_height;
        let gap = self.config.menu_gap;

        let mid_x = self.start_handle.anchor_x.saturating_add(self.end_handle.anchor_x) / 2;
        let top_y = if self.start_handle.anchor_y < self.end_handle.anchor_y {
            self.start_handle.anchor_y
        } else {
            self.end_handle.anchor_y
        };
        let bot_y = if self.start_handle.visual.y1 > self.end_handle.visual.y1 {
            self.start_handle.visual.y1
        } else {
            self.end_handle.visual.y1
        };

        let mut x = mid_x.saturating_sub(width / 2);
        let max_x = viewport.x1.saturating_sub(width);
        if max_x >= viewport.x0 {
            x = x.clamp(viewport.x0, max_x);
        } else {
            x = viewport.x0;
        }

        let above_y = top_y.saturating_sub(height).saturating_sub(gap);
        let mut y = if above_y >= viewport.y0 {
            above_y
        } else {
            bot_y.saturating_add(gap)
        };
        let max_y = viewport.y1.saturating_sub(height);
        if max_y >= viewport.y0 {
            y = y.clamp(viewport.y0, max_y);
        } else {
            y = viewport.y0;
        }

        let clamped_w = width.min(viewport.width());
        let clamped_h = height.min(viewport.height());
        self.menu_rect = IRect::new(x, y, clamped_w, clamped_h);
    }

    /// Returns the hit-tested menu action at `(x, y)` if the menu is visible.
    pub fn hit_test_menu(&self, x: i32, y: i32) -> Option<EditAction> {
        if !self.menu_visible || !self.menu_rect.contains(x, y) {
            return None;
        }
        let mut actions = [EditAction::Copy; MAX_EDIT_ACTIONS];
        let count = self.caps.collect_into(&mut actions);
        if count == 0 {
            return None;
        }
        let rel_x = x.saturating_sub(self.menu_rect.x0);
        let idx = (rel_x / self.config.menu_item_width.max(1)).clamp(0, count as i32 - 1) as usize;
        Some(actions[idx])
    }

    /// Handles a touch/pointer down at `(x, y)`.
    ///
    /// Pressing inside the menu preserves selection and focus and returns
    /// [`TouchSelectEvent::MenuAction`]. Pressing inside either handle's wider
    /// hit target begins dragging and hides the menu. Pressing outside handles,
    /// menu, and `editor_rect` dismisses the selection.
    pub fn on_pointer_down(&mut self, x: i32, y: i32, editor_rect: IRect) -> TouchSelectEvent {
        if !self.active {
            return TouchSelectEvent::Ignored;
        }
        if let Some(action) = self.hit_test_menu(x, y) {
            return TouchSelectEvent::MenuAction(action);
        }
        if self.end_handle.hit.contains(x, y) {
            self.dragging = Some(ActiveHandle::End);
            self.menu_visible = false;
            return TouchSelectEvent::DragStarted(ActiveHandle::End);
        }
        if self.start_handle.hit.contains(x, y) {
            self.dragging = Some(ActiveHandle::Start);
            self.menu_visible = false;
            return TouchSelectEvent::DragStarted(ActiveHandle::Start);
        }
        if !editor_rect.contains(x, y) {
            self.clear();
            return TouchSelectEvent::Dismissed;
        }
        TouchSelectEvent::Ignored
    }

    /// Updates the dragged handle to `target_byte` in `text`, normalizing if
    /// the start and end handles cross each other.
    pub fn on_pointer_move(
        &mut self,
        text: &str,
        target_byte: usize,
        target_anchor: (i32, i32),
    ) -> TouchSelectEvent {
        let Some(handle) = self.dragging else {
            return TouchSelectEvent::Ignored;
        };
        let snapped = snap_to_char_boundary(text, target_byte);
        match handle {
            ActiveHandle::Start => {
                if snapped <= self.range.end {
                    self.range.start = snapped;
                    self.start_handle = HandleGeometry::from_anchor(
                        target_anchor.0,
                        target_anchor.1,
                        self.config.handle_visual_radius,
                        self.config.handle_hit_pad,
                    );
                } else {
                    // Handles crossed: swap active handle to End so dragging continues smoothly.
                    let old_end = self.range.end;
                    let old_end_geom = self.end_handle;
                    self.range = SelectionRange {
                        start: old_end,
                        end: snapped,
                    };
                    self.start_handle = old_end_geom;
                    self.end_handle = HandleGeometry::from_anchor(
                        target_anchor.0,
                        target_anchor.1,
                        self.config.handle_visual_radius,
                        self.config.handle_hit_pad,
                    );
                    self.dragging = Some(ActiveHandle::End);
                }
            }
            ActiveHandle::End => {
                if snapped >= self.range.start {
                    self.range.end = snapped;
                    self.end_handle = HandleGeometry::from_anchor(
                        target_anchor.0,
                        target_anchor.1,
                        self.config.handle_visual_radius,
                        self.config.handle_hit_pad,
                    );
                } else {
                    // Handles crossed: swap active handle to Start so dragging continues smoothly.
                    let old_start = self.range.start;
                    let old_start_geom = self.start_handle;
                    self.range = SelectionRange {
                        start: snapped,
                        end: old_start,
                    };
                    self.end_handle = old_start_geom;
                    self.start_handle = HandleGeometry::from_anchor(
                        target_anchor.0,
                        target_anchor.1,
                        self.config.handle_visual_radius,
                        self.config.handle_hit_pad,
                    );
                    self.dragging = Some(ActiveHandle::Start);
                }
            }
        }
        TouchSelectEvent::RangeChanged(self.range)
    }

    /// Ends the current handle drag and repositions/shows the edit menu.
    pub fn on_pointer_up(&mut self, viewport: IRect) -> TouchSelectEvent {
        if self.dragging.take().is_none() {
            return TouchSelectEvent::Ignored;
        }
        if self.range.is_empty() {
            self.clear();
            return TouchSelectEvent::Dismissed;
        }
        self.reposition_menu(viewport);
        self.menu_visible = !self.menu_rect.is_empty();
        TouchSelectEvent::DragEnded(self.range)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEWPORT: IRect = IRect::new(0, 0, 240, 160);
    const EDITOR: IRect = IRect::new(10, 20, 220, 120);

    #[test]
    fn utf8_boundaries_never_split() {
        let text = "你好hello";
        // '你' is bytes 0..3, '好' is bytes 3..6
        assert_eq!(snap_to_char_boundary(text, 1), 0);
        assert_eq!(snap_to_char_boundary(text, 2), 0);
        assert_eq!(snap_to_char_boundary(text, 3), 3);
        assert_eq!(snap_to_char_boundary(text, 4), 3);
        assert_eq!(snap_to_char_boundary(text, 99), text.len());

        let r = SelectionRange::normalized(text, 5, 1);
        assert_eq!(r, SelectionRange { start: 0, end: 3 });
        assert!(text.is_char_boundary(r.start));
        assert!(text.is_char_boundary(r.end));
    }

    #[test]
    fn handle_hit_target_is_wider_than_visual() {
        let geom = HandleGeometry::from_anchor(50, 60, 6, 12);
        assert_eq!(geom.visual.width(), 12);
        assert_eq!(geom.hit.width(), 36);
        // Point outside visual knob but inside hit padding.
        assert!(!geom.visual.contains(39, 60));
        assert!(geom.hit.contains(39, 60));
    }

    #[test]
    fn drag_hides_menu_handles_crossing_and_repositions() {
        let text = "line1\nline2\n你好";
        let caps = EditMenuCaps::from_bits(EditMenuCaps::COPY | EditMenuCaps::SELECT_ALL);
        let mut state = TouchSelectionState::new(caps, TouchSelectConfig::default());
        state.set_selection(text, 2, 8, (20, 40), (80, 60), VIEWPORT);
        assert!(state.menu_visible);
        assert!(!state.menu_rect.is_empty());

        // Grab start handle using its wider hit area (bottom edge, below menu).
        let ev = state.on_pointer_down(
            state.start_handle.hit.x0 + 1,
            state.start_handle.hit.y1 - 1,
            EDITOR,
        );
        assert_eq!(ev, TouchSelectEvent::DragStarted(ActiveHandle::Start));
        assert!(!state.menu_visible);

        // Drag start handle across end handle into multi-byte character on line 3.
        let ev = state.on_pointer_move(text, 14, (30, 80));
        assert_eq!(
            ev,
            TouchSelectEvent::RangeChanged(SelectionRange { start: 8, end: 12 })
        );
        assert_eq!(state.dragging, Some(ActiveHandle::End));
        assert!(text.is_char_boundary(state.range.start));
        assert!(text.is_char_boundary(state.range.end));

        let ev = state.on_pointer_up(VIEWPORT);
        assert_eq!(
            ev,
            TouchSelectEvent::DragEnded(SelectionRange { start: 8, end: 12 })
        );
        assert!(state.menu_visible);
        assert!(VIEWPORT.contains(state.menu_rect.x0, state.menu_rect.y0));
        assert!(VIEWPORT.contains(state.menu_rect.x1 - 1, state.menu_rect.y1 - 1));
    }

    #[test]
    fn menu_click_preserves_selection_and_outside_click_dismisses() {
        let text = "abcdef";
        let caps = EditMenuCaps::from_bits(EditMenuCaps::COPY | EditMenuCaps::DELETE);
        let mut state = TouchSelectionState::new(caps, TouchSelectConfig::default());
        state.set_selection(text, 1, 5, (10, 10), (50, 10), VIEWPORT);
        // Near top edge, menu falls back below selection and stays inside viewport.
        assert!(state.menu_rect.y0 >= VIEWPORT.y0);
        assert!(state.menu_rect.y1 <= VIEWPORT.y1);

        let ev = state.on_pointer_down(state.menu_rect.x0 + 2, state.menu_rect.y0 + 2, EDITOR);
        assert_eq!(ev, TouchSelectEvent::MenuAction(EditAction::Copy));
        assert!(state.active);
        assert_eq!(state.range, SelectionRange { start: 1, end: 5 });

        let ev = state.on_pointer_down(235, 155, EDITOR);
        assert_eq!(ev, TouchSelectEvent::Dismissed);
        assert!(!state.active);
        assert!(!state.menu_visible);
    }

    #[test]
    fn host_without_clipboard_can_declare_minimal_caps() {
        let caps = EditMenuCaps::NONE.with(EditAction::SelectAll, true);
        let mut out = [EditAction::Copy; MAX_EDIT_ACTIONS];
        assert_eq!(caps.collect_into(&mut out), 1);
        assert_eq!(out[0], EditAction::SelectAll);
    }
}
