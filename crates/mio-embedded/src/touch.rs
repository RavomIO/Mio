//! Configurable minimum touch target expansion and overlap hit-test resolution.
//!
//! Keeps a widget's visual [`IRect`] unchanged while expanding its interactive
//! hit area up to a configurable minimum size, clipped to its parent viewport
//! (scroll container, screen edge, etc.). When expanded regions overlap,
//! [`resolve_touch_hit`] selects at most one enabled candidate deterministically.

use crate::IRect;

/// Minimum touch target dimensions in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct TouchTargetConfig {
    pub min_w: i32,
    pub min_h: i32,
}

impl TouchTargetConfig {
    /// Standard 44×44 px minimum touch target.
    pub const DEFAULT: Self = Self {
        min_w: 44,
        min_h: 44,
    };

    /// Creates a new touch target config, clamping negative values to `0`.
    #[inline]
    pub const fn new(min_w: i32, min_h: i32) -> Self {
        Self {
            min_w: if min_w < 0 { 0 } else { min_w },
            min_h: if min_h < 0 { 0 } else { min_h },
        }
    }
}

impl Default for TouchTargetConfig {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Interactive candidate used by [`resolve_touch_hit`].
///
/// `visual` is the drawn widget rectangle and is never mutated.
/// `clip` is the effective parent clip rectangle (screen bounds, scroll viewport, etc.).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct TouchCandidate {
    pub id: u32,
    pub visual: IRect,
    pub clip: IRect,
    pub enabled: bool,
    pub z_order: i16,
}

impl TouchCandidate {
    /// Creates an enabled candidate at `z_order = 0`.
    #[inline]
    pub const fn new(id: u32, visual: IRect, clip: IRect) -> Self {
        Self {
            id,
            visual,
            clip,
            enabled: true,
            z_order: 0,
        }
    }

    /// Returns a copy with `enabled` set.
    #[inline]
    pub const fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Returns a copy with `z_order` set.
    #[inline]
    pub const fn with_z_order(mut self, z_order: i16) -> Self {
        self.z_order = z_order;
        self
    }
}

/// Expands `visual` to at least `(config.min_w, config.min_h)` centered on
/// `visual`, then clips the result to `clip`.
///
/// Returns [`IRect::EMPTY`] if either `visual` or `clip` is empty.
#[inline]
pub const fn expand_hit_rect(visual: IRect, clip: IRect, config: TouchTargetConfig) -> IRect {
    if visual.is_empty() || clip.is_empty() {
        return IRect::EMPTY;
    }

    let min_w = if config.min_w < 0 { 0 } else { config.min_w };
    let min_h = if config.min_h < 0 { 0 } else { config.min_h };

    let pad_w = min_w.saturating_sub(visual.width());
    let pad_h = min_h.saturating_sub(visual.height());

    let extra_w = if pad_w > 0 { pad_w } else { 0 };
    let extra_h = if pad_h > 0 { pad_h } else { 0 };

    let left = extra_w / 2;
    let right = extra_w - left;
    let top = extra_h / 2;
    let bottom = extra_h - top;

    let expanded = IRect {
        x0: visual.x0.saturating_sub(left),
        y0: visual.y0.saturating_sub(top),
        x1: visual.x1.saturating_add(right),
        y1: visual.y1.saturating_add(bottom),
    };

    expanded.intersect(clip)
}

/// Squared distance in half-pixel units from `(px, py)` to the center of `rect`.
///
/// Uses `i64` to avoid overflow and preserve half-pixel symmetry without floats.
#[inline]
const fn doubled_dist_sq(rect: IRect, px: i32, py: i32) -> i64 {
    let dx = (px as i64) * 2 - ((rect.x0 as i64) + (rect.x1 as i64));
    let dy = (py as i64) * 2 - ((rect.y0 as i64) + (rect.y1 as i64));
    dx * dx + dy * dy
}

/// Resolves a single touch/pointer tap at `(px, py)` against `candidates`.
///
/// Priority rules (strictly deterministic, zero allocation, at most one winner):
/// 1. Disabled candidates (`!enabled`) are ignored.
/// 2. Candidate's expanded & clipped hit rect must contain `(px, py)`.
/// 3. Direct hit on `visual` (inside `clip`) beats expanded-only hits.
/// 4. Closer visual center to `(px, py)` wins.
/// 5. Higher `z_order` breaks distance ties.
/// 6. Later slice index (topmost draw order) breaks remaining ties.
pub fn resolve_touch_hit(
    candidates: &[TouchCandidate],
    px: i32,
    py: i32,
    config: TouchTargetConfig,
) -> Option<u32> {
    let mut best_id: Option<u32> = None;
    let mut best_direct = false;
    let mut best_dist_sq = i64::MAX;
    let mut best_z = i16::MIN;

    for c in candidates {
        if !c.enabled {
            continue;
        }
        let hit = expand_hit_rect(c.visual, c.clip, config);
        if !hit.contains(px, py) {
            continue;
        }
        let direct = c.visual.intersect(c.clip).contains(px, py);
        let dist_sq = doubled_dist_sq(c.visual, px, py);

        let better = match best_id {
            None => true,
            Some(_) => {
                if direct != best_direct {
                    direct
                } else if dist_sq != best_dist_sq {
                    dist_sq < best_dist_sq
                } else {
                    c.z_order >= best_z
                }
            }
        };

        if better {
            best_id = Some(c.id);
            best_direct = direct;
            best_dist_sq = dist_sq;
            best_z = c.z_order;
        }
    }

    best_id
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjacent_icons_keep_visual_and_pick_closest() {
        let screen = IRect::new(0, 0, 240, 120);
        let cfg = TouchTargetConfig::new(40, 40);

        // Two 16x16 icons with a 12px gap; expanded 40x40 hit rects overlap.
        let left_vis = IRect::new(20, 20, 16, 16);
        let right_vis = IRect::new(48, 20, 16, 16);

        let candidates = [
            TouchCandidate::new(1, left_vis, screen),
            TouchCandidate::new(2, right_vis, screen),
        ];

        // Visual geometry is untouched.
        assert_eq!(candidates[0].visual, IRect::new(20, 20, 16, 16));
        assert_eq!(candidates[1].visual, IRect::new(48, 20, 16, 16));

        // Direct hits always pick the tapped icon.
        assert_eq!(resolve_touch_hit(&candidates, 28, 28, cfg), Some(1));
        assert_eq!(resolve_touch_hit(&candidates, 56, 28, cfg), Some(2));

        // Tap in the gap closer to left icon -> 1; closer to right icon -> 2.
        assert_eq!(resolve_touch_hit(&candidates, 39, 28, cfg), Some(1));
        assert_eq!(resolve_touch_hit(&candidates, 45, 28, cfg), Some(2));
    }

    #[test]
    fn scroll_container_clips_expanded_target() {
        let viewport = IRect::new(0, 20, 100, 40);
        let cfg = TouchTargetConfig::new(44, 44);

        // Icon partially scrolled above the top edge of viewport.
        let vis = IRect::new(10, 10, 16, 16);
        let hit = expand_hit_rect(vis, viewport, cfg);

        assert_eq!(hit.y0, viewport.y0);
        assert!(hit.y0 >= viewport.y0 && hit.y1 <= viewport.y1);

        let candidates = [TouchCandidate::new(7, vis, viewport)];
        // Point inside expanded area but outside scroll viewport must miss.
        assert_eq!(resolve_touch_hit(&candidates, 18, 15, cfg), None);
        // Point inside viewport hits.
        assert_eq!(resolve_touch_hit(&candidates, 18, 24, cfg), Some(7));
    }

    #[test]
    fn screen_edge_clamps_expanded_target() {
        let screen = IRect::new(0, 0, 128, 64);
        let cfg = TouchTargetConfig::new(44, 44);

        let corner_icon = IRect::new(0, 0, 12, 12);
        let hit = expand_hit_rect(corner_icon, screen, cfg);

        assert_eq!(hit.x0, 0);
        assert_eq!(hit.y0, 0);
        assert_eq!(hit.x1, 28);
        assert_eq!(hit.y1, 28);

        let candidates = [TouchCandidate::new(3, corner_icon, screen)];
        assert_eq!(resolve_touch_hit(&candidates, -1, 5, cfg), None);
        assert_eq!(resolve_touch_hit(&candidates, 20, 20, cfg), Some(3));
    }

    #[test]
    fn disabled_control_is_ignored() {
        let screen = IRect::new(0, 0, 200, 100);
        let cfg = TouchTargetConfig::new(44, 44);

        let candidates = [
            TouchCandidate::new(1, IRect::new(20, 20, 16, 16), screen).with_enabled(false),
            TouchCandidate::new(2, IRect::new(44, 20, 16, 16), screen).with_enabled(true),
        ];

        // Even directly on disabled icon 1, enabled neighbor 2 wins if within its expanded rect.
        assert_eq!(resolve_touch_hit(&candidates, 32, 28, cfg), Some(2));
        // If only disabled icon is present, tap yields None.
        assert_eq!(resolve_touch_hit(&candidates[..1], 28, 28, cfg), None);
    }

    #[test]
    fn direct_hit_and_z_order_tie_breaking() {
        let screen = IRect::new(0, 0, 200, 100);
        let cfg = TouchTargetConfig::new(44, 44);

        let a = TouchCandidate::new(10, IRect::new(20, 20, 12, 12), screen).with_z_order(1);
        let b = TouchCandidate::new(20, IRect::new(20, 20, 12, 12), screen).with_z_order(5);
        assert_eq!(resolve_touch_hit(&[a, b], 26, 26, cfg), Some(20));
        assert_eq!(resolve_touch_hit(&[b, a], 26, 26, cfg), Some(20));
    }
}
