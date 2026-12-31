//! Zero-heap anchored popup placement with automatic edge avoidance and
//! separated trigger focus.

use crate::IRect;

/// Side of the anchor rectangle where a popup is placed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum PopupSide {
    /// Below the anchor, aligned to its left edge and clamped to viewport.
    #[default]
    Below,
    /// Above the anchor, aligned to its left edge and clamped to viewport.
    Above,
    /// To the right of the anchor, aligned to its top edge and clamped to viewport.
    Right,
    /// To the left of the anchor, aligned to its top edge and clamped to viewport.
    Left,
    /// Fallback when no non-overlapping side has space inside the viewport.
    Clamped,
}

/// Configuration for [`place_popup`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct PopupConfig {
    /// Gap in pixels between the anchor and the popup.
    pub gap: i32,
    /// Inner margin in pixels kept clear around the viewport edges.
    pub margin: i32,
    /// Preferred side relative to the anchor when multiple sides fit.
    pub preferred: PopupSide,
}

impl Default for PopupConfig {
    fn default() -> Self {
        Self {
            gap: 2,
            margin: 2,
            preferred: PopupSide::Below,
        }
    }
}

/// Final computed placement of a popup inside a viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct PopupPlacement {
    /// Final popup bounds in physical pixels, guaranteed inside the viewport.
    pub rect: IRect,
    /// Side chosen relative to the anchor.
    pub side: PopupSide,
    /// Maximum available height (`== rect.height()`).
    pub max_height: i32,
    /// Clamped vertical scroll offset inside the popup (`0..=max_scroll`).
    pub scroll_offset: i32,
    /// Maximum vertical scroll offset (`(desired_h - rect.height()).max(0)`).
    pub max_scroll: i32,
    /// Whether the popup content exceeds `rect.height()` and needs scrolling.
    pub needs_scroll: bool,
    /// Whether the fallback overlapped the anchor because no side had space.
    pub covers_anchor: bool,
}

#[inline]
fn inset_bounds(viewport: IRect, margin: i32) -> IRect {
    let m = margin.max(0);
    let x0 = viewport.x0.saturating_add(m);
    let y0 = viewport.y0.saturating_add(m);
    let x1 = viewport.x1.saturating_sub(m);
    let y1 = viewport.y1.saturating_sub(m);
    if x0 >= x1 || y0 >= y1 {
        viewport
    } else {
        IRect { x0, y0, x1, y1 }
    }
}

#[inline]
fn side_order(preferred: PopupSide) -> [PopupSide; 4] {
    match preferred {
        PopupSide::Below | PopupSide::Clamped => [
            PopupSide::Below,
            PopupSide::Above,
            PopupSide::Right,
            PopupSide::Left,
        ],
        PopupSide::Above => [
            PopupSide::Above,
            PopupSide::Below,
            PopupSide::Right,
            PopupSide::Left,
        ],
        PopupSide::Right => [
            PopupSide::Right,
            PopupSide::Left,
            PopupSide::Below,
            PopupSide::Above,
        ],
        PopupSide::Left => [
            PopupSide::Left,
            PopupSide::Right,
            PopupSide::Below,
            PopupSide::Above,
        ],
    }
}

fn candidate_rect(
    side: PopupSide,
    anchor: IRect,
    desired_w: i32,
    desired_h: i32,
    bounds: IRect,
    gap: i32,
) -> Option<(IRect, bool)> {
    let g = gap.max(0);
    match side {
        PopupSide::Below => {
            let avail_h = bounds.y1.saturating_sub(anchor.y1.saturating_add(g));
            if avail_h <= 0 {
                return None;
            }
            let w = desired_w.min(bounds.width()).max(0);
            let h = desired_h.min(avail_h).max(0);
            if w <= 0 || h <= 0 {
                return None;
            }
            let max_x = bounds.x1.saturating_sub(w);
            let x = anchor.x0.clamp(bounds.x0, max_x.max(bounds.x0));
            let y = anchor.y1.saturating_add(g);
            let rect = IRect::new(x, y, w, h);
            let fits_full = w == desired_w && h == desired_h;
            Some((rect, fits_full))
        }
        PopupSide::Above => {
            let avail_h = anchor.y0.saturating_sub(g).saturating_sub(bounds.y0);
            if avail_h <= 0 {
                return None;
            }
            let w = desired_w.min(bounds.width()).max(0);
            let h = desired_h.min(avail_h).max(0);
            if w <= 0 || h <= 0 {
                return None;
            }
            let max_x = bounds.x1.saturating_sub(w);
            let x = anchor.x0.clamp(bounds.x0, max_x.max(bounds.x0));
            let y = anchor.y0.saturating_sub(g).saturating_sub(h);
            let rect = IRect::new(x, y, w, h);
            let fits_full = w == desired_w && h == desired_h;
            Some((rect, fits_full))
        }
        PopupSide::Right => {
            let avail_w = bounds.x1.saturating_sub(anchor.x1.saturating_add(g));
            if avail_w <= 0 {
                return None;
            }
            let w = desired_w.min(avail_w).max(0);
            let h = desired_h.min(bounds.height()).max(0);
            if w <= 0 || h <= 0 {
                return None;
            }
            let max_y = bounds.y1.saturating_sub(h);
            let x = anchor.x1.saturating_add(g);
            let y = anchor.y0.clamp(bounds.y0, max_y.max(bounds.y0));
            let rect = IRect::new(x, y, w, h);
            let fits_full = w == desired_w && h == desired_h;
            Some((rect, fits_full))
        }
        PopupSide::Left => {
            let avail_w = anchor.x0.saturating_sub(g).saturating_sub(bounds.x0);
            if avail_w <= 0 {
                return None;
            }
            let w = desired_w.min(avail_w).max(0);
            let h = desired_h.min(bounds.height()).max(0);
            if w <= 0 || h <= 0 {
                return None;
            }
            let max_y = bounds.y1.saturating_sub(h);
            let x = anchor.x0.saturating_sub(g).saturating_sub(w);
            let y = anchor.y0.clamp(bounds.y0, max_y.max(bounds.y0));
            let rect = IRect::new(x, y, w, h);
            let fits_full = w == desired_w && h == desired_h;
            Some((rect, fits_full))
        }
        PopupSide::Clamped => None,
    }
}

/// Computes a popup rectangle relative to `anchor` within `viewport`.
///
/// Returns `None` if `anchor` is empty, `viewport` is empty, requested size is
/// non-positive, or `anchor` is completely outside the viewport bounds (e.g.
/// scrolled away or hidden).
pub fn place_popup(
    anchor: IRect,
    desired_w: i32,
    desired_h: i32,
    viewport: IRect,
    scroll_offset: i32,
    config: PopupConfig,
) -> Option<PopupPlacement> {
    if anchor.is_empty() || viewport.is_empty() || desired_w <= 0 || desired_h <= 0 {
        return None;
    }
    let bounds = inset_bounds(viewport, config.margin);
    if anchor.intersect(bounds).is_empty() {
        return None;
    }

    let order = side_order(config.preferred);
    let mut best: Option<(PopupSide, IRect, i64)> = None;

    for side in order {
        if let Some((rect, fits_full)) =
            candidate_rect(side, anchor, desired_w, desired_h, bounds, config.gap)
        {
            if fits_full {
                let max_scroll = (desired_h - rect.height()).max(0);
                return Some(PopupPlacement {
                    rect,
                    side,
                    max_height: rect.height(),
                    scroll_offset: scroll_offset.clamp(0, max_scroll),
                    max_scroll,
                    needs_scroll: max_scroll > 0,
                    covers_anchor: false,
                });
            }
            let area = (rect.width() as i64) * (rect.height() as i64);
            if best.is_none_or(|(_, _, best_area)| area > best_area) {
                best = Some((side, rect, area));
            }
        }
    }

    if let Some((side, rect, _)) = best {
        let max_scroll = (desired_h - rect.height()).max(0);
        return Some(PopupPlacement {
            rect,
            side,
            max_height: rect.height(),
            scroll_offset: scroll_offset.clamp(0, max_scroll),
            max_scroll,
            needs_scroll: max_scroll > 0,
            covers_anchor: false,
        });
    }

    // Fallback: clamp inside viewport bounds when anchor leaves no free side.
    let w = desired_w.min(bounds.width());
    let h = desired_h.min(bounds.height());
    let x = bounds.x0 + (bounds.width() - w) / 2;
    let y = bounds.y0 + (bounds.height() - h) / 2;
    let rect = IRect::new(x, y, w, h);
    let max_scroll = (desired_h - rect.height()).max(0);
    Some(PopupPlacement {
        rect,
        side: PopupSide::Clamped,
        max_height: rect.height(),
        scroll_offset: scroll_offset.clamp(0, max_scroll),
        max_scroll,
        needs_scroll: max_scroll > 0,
        covers_anchor: !rect.intersect(anchor).is_empty(),
    })
}

/// State for a popup whose visual positioning anchor is decoupled from its
/// keyboard focus/activation trigger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct AnchoredPopup {
    /// Whether the popup is currently open.
    pub open: bool,
    /// Widget ID that retains keyboard focus and activation handling.
    pub trigger_id: u32,
    /// Widget ID whose final layout rectangle anchors the popup.
    pub anchor_id: u32,
    /// Vertical scroll offset inside the popup when clamped.
    pub scroll_offset: i32,
    last_rect: IRect,
}

impl AnchoredPopup {
    /// Creates a closed popup state binding `trigger_id` and `anchor_id`.
    #[inline]
    pub const fn new(trigger_id: u32, anchor_id: u32) -> Self {
        Self {
            open: false,
            trigger_id,
            anchor_id,
            scroll_offset: 0,
            last_rect: IRect::EMPTY,
        }
    }

    /// Opens the popup for a trigger/anchor pair and resets internal scroll.
    #[inline]
    pub fn open_for(&mut self, trigger_id: u32, anchor_id: u32) {
        self.open = true;
        self.trigger_id = trigger_id;
        self.anchor_id = anchor_id;
        self.scroll_offset = 0;
    }

    /// Closes the popup and returns the previous rendered rectangle to clear, if any.
    #[inline]
    pub fn close(&mut self) -> Option<IRect> {
        self.open = false;
        self.scroll_offset = 0;
        let prev = self.last_rect;
        self.last_rect = IRect::EMPTY;
        (!prev.is_empty()).then_some(prev)
    }

    /// Updates placement from the latest laid-out `anchor` rectangle.
    ///
    /// Returns `(placement, dirty_rect)`. When the popup closes or its anchor
    /// disappears, `placement` is `None` and `dirty_rect` contains the previous
    /// popup rectangle so callers can repaint without leaving ghosts.
    pub fn update(
        &mut self,
        anchor: Option<IRect>,
        desired_w: i32,
        desired_h: i32,
        viewport: IRect,
        config: PopupConfig,
    ) -> (Option<PopupPlacement>, Option<IRect>) {
        if !self.open {
            return (None, self.close());
        }
        let Some(anchor_rect) = anchor else {
            let dirty = self.clear_last();
            return (None, dirty);
        };
        let Some(placement) = place_popup(
            anchor_rect,
            desired_w,
            desired_h,
            viewport,
            self.scroll_offset,
            config,
        ) else {
            let dirty = self.clear_last();
            return (None, dirty);
        };

        self.scroll_offset = placement.scroll_offset;
        let prev = self.last_rect;
        self.last_rect = placement.rect;
        let dirty = if prev == placement.rect {
            None
        } else {
            let u = prev.union(placement.rect);
            (!u.is_empty()).then_some(u)
        };
        (Some(placement), dirty)
    }

    #[inline]
    fn clear_last(&mut self) -> Option<IRect> {
        let prev = self.last_rect;
        self.last_rect = IRect::EMPTY;
        (!prev.is_empty()).then_some(prev)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VP: IRect = IRect::new(0, 0, 240, 160);

    #[test]
    fn places_in_all_four_corners_without_covering_anchor() {
        let cfg = PopupConfig::default();

        // Top-left -> Below
        let tl = IRect::new(4, 4, 40, 18);
        let p = place_popup(tl, 80, 40, VP, 0, cfg).unwrap();
        assert_eq!(p.side, PopupSide::Below);
        assert!(p.rect.intersect(tl).is_empty());
        assert!(!p.covers_anchor);

        // Top-right -> Below, clamped left into viewport
        let tr = IRect::new(196, 4, 40, 18);
        let p = place_popup(tr, 80, 40, VP, 0, cfg).unwrap();
        assert_eq!(p.side, PopupSide::Below);
        assert!(p.rect.x1 <= VP.x1 - cfg.margin);
        assert!(p.rect.intersect(tr).is_empty());

        // Bottom-left -> Above
        let bl = IRect::new(4, 138, 40, 18);
        let p = place_popup(bl, 80, 40, VP, 0, cfg).unwrap();
        assert_eq!(p.side, PopupSide::Above);
        assert!(p.rect.y0 >= VP.y0 + cfg.margin);
        assert!(p.rect.intersect(bl).is_empty());

        // Bottom-right -> Above, clamped left
        let br = IRect::new(196, 138, 40, 18);
        let p = place_popup(br, 80, 40, VP, 0, cfg).unwrap();
        assert_eq!(p.side, PopupSide::Above);
        assert!(p.rect.x1 <= VP.x1 - cfg.margin);
        assert!(p.rect.intersect(br).is_empty());
    }

    #[test]
    fn wraps_and_narrows_with_scroll_when_viewport_is_small() {
        let narrow = IRect::new(0, 0, 90, 70);
        let anchor = IRect::new(8, 28, 30, 14);
        let p = place_popup(anchor, 120, 100, narrow, 500, PopupConfig::default()).unwrap();
        assert!(p.rect.x0 >= 2 && p.rect.x1 <= 88);
        assert!(p.rect.y0 >= 2 && p.rect.y1 <= 68);
        assert!(p.needs_scroll);
        assert_eq!(p.scroll_offset, p.max_scroll);
        assert!(p.max_scroll > 0);
        assert!(!p.covers_anchor);
    }

    #[test]
    fn scrolled_out_anchor_returns_none_and_clears_ghost_rect() {
        let mut popup = AnchoredPopup::new(10, 20);
        popup.open_for(10, 20);
        assert_eq!(popup.trigger_id, 10);
        assert_eq!(popup.anchor_id, 20);

        let anchor = IRect::new(20, 20, 40, 16);
        let (p1, dirty1) = popup.update(Some(anchor), 80, 40, VP, PopupConfig::default());
        let first_rect = p1.unwrap().rect;
        assert_eq!(dirty1, Some(first_rect));

        // Trigger id stays decoupled while anchor moves out of viewport (e.g. scrolled away).
        let offscreen = IRect::new(20, -40, 40, 16);
        let (p2, dirty2) = popup.update(Some(offscreen), 80, 40, VP, PopupConfig::default());
        assert!(p2.is_none());
        assert_eq!(dirty2, Some(first_rect));
        assert_eq!(popup.trigger_id, 10);

        // Next frame produces no redundant dirty rect.
        let (p3, dirty3) = popup.update(None, 80, 40, VP, PopupConfig::default());
        assert!(p3.is_none());
        assert!(dirty3.is_none());
    }
}
