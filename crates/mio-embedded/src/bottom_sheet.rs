//! Continuous draggable-and-scrollable bottom sheet state machine.
//!
//! Inspired by Flutter's `DraggableScrollableSheet`:
//! - Dragging upward expands the sheet from `min_height` through `default_height`
//!   to `max_height`, and only passes leftover displacement to inner `scroll_y`
//!   once fully expanded.
//! - Dragging downward scrolls `scroll_y` back to `0` first, and only collapses
//!   the sheet once the content is back at the top.
//! - Key-mode actions (`step_expand`, `step_collapse`, `snap_to`) mirror pointer drag.
//! - `#![no_std]`, zero-heap, `Copy`.

use crate::IRect;

/// Named height detent for a bottom sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum SheetDetent {
    Collapsed,
    Default,
    Expanded,
}

/// Configuration bounds for a [`BottomSheetState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct BottomSheetConfig {
    pub min_height: i32,
    pub default_height: i32,
    pub max_height: i32,
    pub viewport_height: i32,
    pub header_height: i32,
    pub content_height: i32,
}

impl BottomSheetConfig {
    /// Clamps heights into a valid monotonic order within `viewport_height`.
    #[inline]
    pub const fn normalized(self) -> Self {
        let viewport_height = if self.viewport_height < 0 {
            0
        } else {
            self.viewport_height
        };
        let min_height = clamp_i32(self.min_height, 0, viewport_height);
        let max_height = clamp_i32(self.max_height, min_height, viewport_height);
        let default_height = clamp_i32(self.default_height, min_height, max_height);
        let header_height = if self.header_height < 0 {
            0
        } else {
            self.header_height
        };
        let content_height = if self.content_height < 0 {
            0
        } else {
            self.content_height
        };
        Self {
            min_height,
            default_height,
            max_height,
            viewport_height,
            header_height,
            content_height,
        }
    }

    /// Returns the sheet height for a named detent.
    #[inline]
    pub const fn height_for(self, detent: SheetDetent) -> i32 {
        match detent {
            SheetDetent::Collapsed => self.min_height,
            SheetDetent::Default => self.default_height,
            SheetDetent::Expanded => self.max_height,
        }
    }
}

/// State machine for a continuous draggable-and-scrollable bottom sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct BottomSheetState {
    config: BottomSheetConfig,
    height: i32,
    scroll_y: i32,
    dragging: bool,
    drag_start_height: i32,
    drag_start_scroll_y: i32,
    last_pointer_y: i32,
}

impl BottomSheetState {
    /// Creates a new sheet initialized at `default_height` with `scroll_y = 0`.
    #[inline]
    pub const fn new(config: BottomSheetConfig) -> Self {
        let config = config.normalized();
        Self {
            config,
            height: config.default_height,
            scroll_y: 0,
            dragging: false,
            drag_start_height: config.default_height,
            drag_start_scroll_y: 0,
            last_pointer_y: 0,
        }
    }

    /// Returns the normalized configuration.
    #[inline]
    pub const fn config(&self) -> BottomSheetConfig {
        self.config
    }

    /// Current sheet height in pixels.
    #[inline]
    pub const fn height(&self) -> i32 {
        self.height
    }

    /// Current inner content scroll offset in pixels.
    #[inline]
    pub const fn scroll_y(&self) -> i32 {
        self.scroll_y
    }

    /// Whether a pointer drag gesture is active.
    #[inline]
    pub const fn is_dragging(&self) -> bool {
        self.dragging
    }

    /// Whether the sheet is currently at `min_height`.
    #[inline]
    pub const fn is_collapsed(&self) -> bool {
        self.height <= self.config.min_height
    }

    /// Whether the sheet is currently at `max_height`.
    #[inline]
    pub const fn is_expanded(&self) -> bool {
        self.height >= self.config.max_height
    }

    /// Visible inner content height at the sheet's current height.
    #[inline]
    pub const fn content_viewport_height(&self) -> i32 {
        let h = self.height.saturating_sub(self.config.header_height);
        if h < 0 { 0 } else { h }
    }

    /// Maximum valid `scroll_y` when the sheet is expanded to `max_height`.
    #[inline]
    pub const fn max_scroll(&self) -> i32 {
        let expanded_view = self
            .config
            .max_height
            .saturating_sub(self.config.header_height);
        let expanded_view = if expanded_view < 0 { 0 } else { expanded_view };
        let max = self.config.content_height.saturating_sub(expanded_view);
        if max < 0 { 0 } else { max }
    }

    /// Starts a pointer drag gesture at `pointer_y`.
    #[inline]
    pub fn begin_drag(&mut self, pointer_y: i32) {
        self.dragging = true;
        self.drag_start_height = self.height;
        self.drag_start_scroll_y = self.scroll_y;
        self.last_pointer_y = pointer_y;
    }

    /// Updates an active pointer drag gesture to `pointer_y`.
    #[inline]
    pub fn drag_to(&mut self, pointer_y: i32) {
        if !self.dragging {
            return;
        }
        let dy = pointer_y.saturating_sub(self.last_pointer_y);
        self.last_pointer_y = pointer_y;
        self.apply_drag_delta(dy);
    }

    /// Ends an active pointer drag gesture at the current state.
    #[inline]
    pub fn end_drag(&mut self) {
        self.dragging = false;
    }

    /// Cancels an active pointer drag gesture, restoring the pre-drag state without jumping.
    #[inline]
    pub fn cancel_drag(&mut self) {
        if !self.dragging {
            return;
        }
        self.height = clamp_i32(
            self.drag_start_height,
            self.config.min_height,
            self.config.max_height,
        );
        self.scroll_y = clamp_i32(self.drag_start_scroll_y, 0, self.max_scroll());
        self.dragging = false;
    }

    /// Applies a vertical displacement `dy`:
    /// - `dy < 0` (up): expand sheet to `max_height`, then scroll content down.
    /// - `dy > 0` (down): scroll content back to `0`, then collapse sheet to `min_height`.
    pub fn apply_drag_delta(&mut self, dy: i32) {
        if dy < 0 {
            let mut remaining = dy.saturating_neg();
            let expand_room = self.config.max_height.saturating_sub(self.height);
            let expand = remaining.min(expand_room);
            self.height = self.height.saturating_add(expand);
            remaining = remaining.saturating_sub(expand);

            if remaining > 0 && self.height >= self.config.max_height {
                let scroll_room = self.max_scroll().saturating_sub(self.scroll_y);
                let scroll = remaining.min(scroll_room);
                self.scroll_y = self.scroll_y.saturating_add(scroll);
            }
        } else if dy > 0 {
            let mut remaining = dy;
            let scroll_back = remaining.min(self.scroll_y);
            self.scroll_y = self.scroll_y.saturating_sub(scroll_back);
            remaining = remaining.saturating_sub(scroll_back);

            if remaining > 0 && self.scroll_y == 0 {
                let collapse_room = self.height.saturating_sub(self.config.min_height);
                let collapse = remaining.min(collapse_room);
                self.height = self.height.saturating_sub(collapse);
            }
        }
    }

    /// Key-mode action: expand sheet (or scroll content forward once expanded).
    #[inline]
    pub fn step_expand(&mut self, step: i32) {
        if step > 0 {
            self.apply_drag_delta(step.saturating_neg());
        }
    }

    /// Key-mode action: scroll content back to top (or collapse sheet once at top).
    #[inline]
    pub fn step_collapse(&mut self, step: i32) {
        if step > 0 {
            self.apply_drag_delta(step);
        }
    }

    /// Key-mode action: snap directly to a named detent.
    #[inline]
    pub fn snap_to(&mut self, detent: SheetDetent) {
        let target = self.config.height_for(detent);
        self.height = clamp_i32(target, self.config.min_height, self.config.max_height);
        if self.height < self.config.max_height {
            self.scroll_y = 0;
        } else {
            self.scroll_y = clamp_i32(self.scroll_y, 0, self.max_scroll());
        }
        self.dragging = false;
    }

    /// Updates `viewport_height` (e.g. on screen rotation) and re-clamps state without jumping.
    pub fn set_viewport_height(&mut self, new_viewport_height: i32) {
        let mut cfg = self.config;
        cfg.viewport_height = new_viewport_height;
        self.config = cfg.normalized();
        self.height = clamp_i32(self.height, self.config.min_height, self.config.max_height);
        self.scroll_y = clamp_i32(self.scroll_y, 0, self.max_scroll());
        self.drag_start_height = clamp_i32(
            self.drag_start_height,
            self.config.min_height,
            self.config.max_height,
        );
        self.drag_start_scroll_y = clamp_i32(self.drag_start_scroll_y, 0, self.max_scroll());
    }

    /// Updates `content_height` and clamps `scroll_y`.
    pub fn set_content_height(&mut self, new_content_height: i32) {
        let mut cfg = self.config;
        cfg.content_height = new_content_height;
        self.config = cfg.normalized();
        self.scroll_y = clamp_i32(self.scroll_y, 0, self.max_scroll());
        self.drag_start_scroll_y = clamp_i32(self.drag_start_scroll_y, 0, self.max_scroll());
    }

    /// Returns the sheet's screen-space bounds anchored to the bottom of `viewport`.
    #[inline]
    pub const fn sheet_rect(&self, viewport: IRect) -> IRect {
        let h = clamp_i32(self.height, 0, viewport.height());
        IRect::new(viewport.x0, viewport.y1.saturating_sub(h), viewport.width(), h)
    }

    /// Returns the scrollable content bounds inside `sheet_rect`, below `header_height`.
    #[inline]
    pub const fn content_rect(&self, viewport: IRect) -> IRect {
        let sheet = self.sheet_rect(viewport);
        let top = sheet.y0.saturating_add(self.config.header_height);
        if top >= sheet.y1 {
            return IRect::EMPTY;
        }
        IRect::new(sheet.x0, top, sheet.width(), sheet.y1.saturating_sub(top))
    }

    /// Returns the clicked row index inside the scrollable content, or `None` if collapsed
    /// or outside the visible content area.
    pub fn hit_test_row(
        &self,
        viewport: IRect,
        px: i32,
        py: i32,
        row_height: i32,
        row_count: usize,
    ) -> Option<usize> {
        if self.is_collapsed() || row_height <= 0 || row_count == 0 {
            return None;
        }
        let content = self.content_rect(viewport);
        if content.is_empty() || px < content.x0 || px >= content.x1 || py < content.y0 || py >= content.y1 {
            return None;
        }
        let y_in_content = py.saturating_sub(content.y0).saturating_add(self.scroll_y);
        if y_in_content < 0 {
            return None;
        }
        let idx = (y_in_content / row_height) as usize;
        if idx < row_count { Some(idx) } else { None }
    }
}

#[inline]
const fn clamp_i32(value: i32, min: i32, max: i32) -> i32 {
    if value < min {
        min
    } else if value > max {
        max
    } else {
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_config() -> BottomSheetConfig {
        BottomSheetConfig {
            min_height: 40,
            default_height: 120,
            max_height: 240,
            viewport_height: 320,
            header_height: 24,
            content_height: 500,
        }
    }

    #[test]
    fn large_single_delta_matches_small_incremental_deltas() {
        let mut single = BottomSheetState::new(sample_config());
        let mut stepped = BottomSheetState::new(sample_config());

        // Drag up across max_height and into inner scroll.
        single.apply_drag_delta(-260);
        for _ in 0..26 {
            stepped.apply_drag_delta(-10);
        }
        assert_eq!(single.height(), stepped.height());
        assert_eq!(single.scroll_y(), stepped.scroll_y());
        assert_eq!(single.height(), 240);
        assert_eq!(single.scroll_y(), 140);

        // Drag back down across scroll_y == 0 and into collapse.
        single.apply_drag_delta(260);
        for _ in 0..26 {
            stepped.apply_drag_delta(10);
        }
        assert_eq!(single.height(), stepped.height());
        assert_eq!(single.scroll_y(), stepped.scroll_y());
        assert_eq!(single.scroll_y(), 0);
        assert_eq!(single.height(), 120);
    }

    #[test]
    fn short_content_does_not_scroll_past_zero() {
        let mut cfg = sample_config();
        cfg.content_height = 100; // fits inside expanded view (240 - 24 = 216)
        let mut sheet = BottomSheetState::new(cfg);

        sheet.apply_drag_delta(-300);
        assert_eq!(sheet.height(), 240);
        assert_eq!(sheet.scroll_y(), 0);
        assert_eq!(sheet.max_scroll(), 0);
    }

    #[test]
    fn rotation_and_cancel_do_not_jump_or_go_out_of_bounds() {
        let mut sheet = BottomSheetState::new(sample_config());
        sheet.begin_drag(200);
        sheet.drag_to(0); // +200 up
        assert_eq!(sheet.height(), 240);
        assert_eq!(sheet.scroll_y(), 80);

        // Cancel restores exact pre-drag state.
        sheet.cancel_drag();
        assert!(!sheet.is_dragging());
        assert_eq!(sheet.height(), 120);
        assert_eq!(sheet.scroll_y(), 0);

        // Expand & scroll, then simulate portrait->landscape rotation.
        sheet.apply_drag_delta(-300);
        let prev_scroll = sheet.scroll_y();
        assert!(prev_scroll > 0);
        sheet.set_viewport_height(180);
        assert_eq!(sheet.height(), 180);
        assert!(sheet.scroll_y() <= sheet.max_scroll());
    }

    #[test]
    fn collapsed_sheet_blocks_hidden_row_clicks() {
        let viewport = IRect::new(0, 0, 240, 320);
        let mut sheet = BottomSheetState::new(sample_config());
        sheet.snap_to(SheetDetent::Collapsed);
        assert!(sheet.is_collapsed());
        assert_eq!(sheet.hit_test_row(viewport, 50, 310, 20, 20), None);

        sheet.snap_to(SheetDetent::Expanded);
        let content = sheet.content_rect(viewport);
        assert_eq!(sheet.hit_test_row(viewport, 50, content.y0 + 25, 20, 20), Some(1));
    }

    #[test]
    fn key_mode_matches_drag_semantics() {
        let mut by_key = BottomSheetState::new(sample_config());
        let mut by_drag = BottomSheetState::new(sample_config());

        by_key.step_expand(180);
        by_drag.apply_drag_delta(-180);
        assert_eq!(by_key.height(), by_drag.height());
        assert_eq!(by_key.scroll_y(), by_drag.scroll_y());

        by_key.step_collapse(90);
        by_drag.apply_drag_delta(90);
        assert_eq!(by_key.height(), by_drag.height());
        assert_eq!(by_key.scroll_y(), by_drag.scroll_y());
    }
}
