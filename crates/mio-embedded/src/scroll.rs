//! Zero-heap 1D scroll viewport helper for focus auto-scroll.

/// Vertical (or single-axis) scroll viewport that computes the minimal scroll offset
/// required to keep a focused control visible.
///
/// All coordinates and lengths are in pixels (`i32`). Negative lengths are clamped to `0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ScrollViewport {
    /// Current scroll offset from the start of the content (`>= 0`).
    pub offset: i32,
    /// Visible viewport length (`>= 0`).
    pub viewport_len: i32,
    /// Total content length (`>= 0`).
    pub content_len: i32,
}

impl ScrollViewport {
    /// Creates a new scroll viewport at offset `0`.
    #[inline]
    pub const fn new(viewport_len: i32, content_len: i32) -> Self {
        Self {
            offset: 0,
            viewport_len: if viewport_len < 0 { 0 } else { viewport_len },
            content_len: if content_len < 0 { 0 } else { content_len },
        }
    }

    /// Maximum valid scroll offset (`max(0, content_len - viewport_len)`).
    #[inline]
    pub const fn max_offset(self) -> i32 {
        let viewport = if self.viewport_len < 0 {
            0
        } else {
            self.viewport_len
        };
        let content = if self.content_len < 0 {
            0
        } else {
            self.content_len
        };
        let diff = content.saturating_sub(viewport);
        if diff < 0 { 0 } else { diff }
    }

    /// Clamps `self.offset` to `0..=self.max_offset()` and returns the updated offset.
    #[inline]
    pub const fn clamp_offset(&mut self) -> i32 {
        let max = self.max_offset();
        let clamped = if self.offset < 0 {
            0
        } else if self.offset > max {
            max
        } else {
            self.offset
        };
        self.offset = clamped;
        clamped
    }

    /// Updates `viewport_len` (clamped `>= 0`) and re-clamps `offset`.
    #[inline]
    pub const fn set_viewport_len(&mut self, viewport_len: i32) -> i32 {
        self.viewport_len = if viewport_len < 0 { 0 } else { viewport_len };
        self.clamp_offset()
    }

    /// Updates `content_len` (clamped `>= 0`) and re-clamps `offset`.
    #[inline]
    pub const fn set_content_len(&mut self, content_len: i32) -> i32 {
        self.content_len = if content_len < 0 { 0 } else { content_len };
        self.clamp_offset()
    }

    /// Returns `true` if `[item_start, item_start + item_len)` is completely visible
    /// within the current viewport `[offset, offset + viewport_len)`.
    #[inline]
    pub const fn is_visible(self, item_start: i32, item_len: i32) -> bool {
        let viewport = if self.viewport_len < 0 {
            0
        } else {
            self.viewport_len
        };
        let len = if item_len < 0 { 0 } else { item_len };
        let item_end = item_start.saturating_add(len);
        let view_start = self.offset;
        let view_end = view_start.saturating_add(viewport);
        item_start >= view_start && item_end <= view_end
    }

    /// Scrolls minimally so that `[item_start, item_start + item_len)` is visible.
    ///
    /// - Already visible items do not change `offset`.
    /// - Items above the viewport align their start edge with the viewport start.
    /// - Items below the viewport align their end edge with the viewport end.
    /// - Oversized items (`item_len >= viewport_len`) align their start edge with the viewport start.
    /// - The resulting offset is always clamped to `0..=self.max_offset()`.
    #[inline]
    pub const fn scroll_into_view(&mut self, item_start: i32, item_len: i32) -> i32 {
        let new_offset = scroll_into_view_offset(
            self.offset,
            self.viewport_len,
            self.content_len,
            item_start,
            item_len,
        );
        self.offset = new_offset;
        new_offset
    }
}

/// Pure function computing the minimal scroll offset to keep `[item_start, item_start + item_len)`
/// visible within a viewport of length `viewport_len` over content of length `content_len`.
#[inline]
pub const fn scroll_into_view_offset(
    offset: i32,
    viewport_len: i32,
    content_len: i32,
    item_start: i32,
    item_len: i32,
) -> i32 {
    let viewport = if viewport_len < 0 { 0 } else { viewport_len };
    let content = if content_len < 0 { 0 } else { content_len };
    let len = if item_len < 0 { 0 } else { item_len };
    let max_offset = {
        let diff = content.saturating_sub(viewport);
        if diff < 0 { 0 } else { diff }
    };

    let cur = if offset < 0 {
        0
    } else if offset > max_offset {
        max_offset
    } else {
        offset
    };

    let item_end = item_start.saturating_add(len);
    let view_end = cur.saturating_add(viewport);

    let target = if len >= viewport {
        // Oversized control: align its start edge to the viewport start.
        item_start
    } else if item_start < cur {
        // Above viewport: scroll up just enough to reveal the start edge.
        item_start
    } else if item_end > view_end {
        // Below viewport: scroll down just enough to reveal the end edge.
        item_end.saturating_sub(viewport)
    } else {
        // Already completely visible: do not jump.
        cur
    };

    if target < 0 {
        0
    } else if target > max_offset {
        max_offset
    } else {
        target
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_item_does_not_jump() {
        let mut vp = ScrollViewport::new(100, 300);
        vp.offset = 50;
        assert!(vp.is_visible(50, 20));
        assert!(vp.is_visible(120, 30));
        assert_eq!(vp.scroll_into_view(50, 20), 50);
        assert_eq!(vp.scroll_into_view(120, 30), 50);
        assert_eq!(vp.offset, 50);
    }

    #[test]
    fn scroll_down_and_up_minimal() {
        // Mixed-height form: [0..30), [30..80), [80..115), [115..180), [180..220)
        let mut vp = ScrollViewport::new(100, 220);

        // Move focus down to [115..180): end is 180, viewport is 100 -> offset 80.
        assert_eq!(vp.scroll_into_view(115, 65), 80);
        assert!(vp.is_visible(115, 65));

        // Move focus down to last item [180..220): offset 120 (max_offset).
        assert_eq!(vp.scroll_into_view(180, 40), 120);
        assert!(vp.is_visible(180, 40));

        // Move focus up to [30..80): start is 30 < 120 -> offset 30.
        assert_eq!(vp.scroll_into_view(30, 50), 30);
        assert!(vp.is_visible(30, 50));

        // Move focus to first item [0..30): offset 0.
        assert_eq!(vp.scroll_into_view(0, 30), 0);
        assert!(vp.is_visible(0, 30));
    }

    #[test]
    fn oversized_control_aligns_start() {
        let mut vp = ScrollViewport::new(64, 240);
        // Item taller than viewport (height 120 > 64) at y=80.
        assert_eq!(vp.scroll_into_view(80, 120), 80);

        // Oversized item near the end is clamped to max_offset (176).
        assert_eq!(vp.scroll_into_view(200, 120), 176);
    }

    #[test]
    fn content_shortened_and_viewport_shrunk() {
        let mut vp = ScrollViewport::new(100, 300);
        vp.offset = 200;

        // Content shrinks to 160 -> max_offset becomes 60.
        assert_eq!(vp.set_content_len(160), 60);
        assert_eq!(vp.offset, 60);

        // Content shrinks shorter than viewport -> offset becomes 0.
        assert_eq!(vp.set_content_len(80), 0);
        assert_eq!(vp.max_offset(), 0);

        // Viewport shrinks from 100 to 40 -> max_offset becomes 40.
        assert_eq!(vp.set_viewport_len(40), 0);
        assert_eq!(vp.max_offset(), 40);
        assert_eq!(vp.scroll_into_view(50, 30), 40);
    }

    #[test]
    fn negative_lengths_and_zero_viewport_are_safe() {
        let mut vp = ScrollViewport::new(-10, -20);
        assert_eq!(vp.viewport_len, 0);
        assert_eq!(vp.content_len, 0);
        assert_eq!(vp.max_offset(), 0);
        assert_eq!(vp.scroll_into_view(50, -5), 0);
        assert_eq!(scroll_into_view_offset(-5, 0, 100, 20, 10), 20);
    }
}
