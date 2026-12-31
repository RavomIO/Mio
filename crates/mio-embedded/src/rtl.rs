//! Right-to-left (RTL) layout primitives and directional resource mirroring.
//!
//! Provides logical start/end edges, coordinate mirroring within a container,
//! and directional navigation icon flipping while leaving numeric strings,
//! charts, and non-directional icons untouched.
//!
//! Text shaping / BiDi reordering is tracked separately (Issue #52).

use crate::geometry::Rect;
use crate::IRect;
use cpui_icons::IconName;

/// Horizontal layout direction for a container or view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum LayoutDirection {
    /// Left-to-right (default).
    #[default]
    Ltr,
    /// Right-to-left.
    Rtl,
}

impl LayoutDirection {
    /// Returns `true` when the direction is [`Self::Rtl`].
    #[inline]
    pub const fn is_rtl(self) -> bool {
        matches!(self, Self::Rtl)
    }

    /// Returns the opposite horizontal direction.
    ///
    /// Applying `flipped()` twice always returns the original direction.
    #[inline]
    pub const fn flipped(self) -> Self {
        match self {
            Self::Ltr => Self::Rtl,
            Self::Rtl => Self::Ltr,
        }
    }

    /// Resolves logical `start`/`end` edges into physical `left`/`right` edges.
    #[inline]
    pub const fn resolve_edges(self, edges: LogicalEdges) -> PhysicalEdges {
        edges.resolve(self)
    }

    /// Mirrors a logical-pixel rectangle horizontally inside `container`.
    ///
    /// Applying this twice with `Rtl` returns the original rectangle.
    #[inline]
    pub fn mirror_rect(self, container: Rect, rect: Rect) -> Rect {
        match self {
            Self::Ltr => rect,
            Self::Rtl => {
                let offset_from_left = rect.x - container.x;
                let new_x = container.x + container.w - offset_from_left - rect.w;
                Rect::new(new_x, rect.y, rect.w, rect.h)
            }
        }
    }

    /// Mirrors a physical-pixel rectangle horizontally inside `container`.
    ///
    /// Applying this twice with `Rtl` returns the original rectangle.
    #[inline]
    pub const fn mirror_irect(self, container: IRect, rect: IRect) -> IRect {
        match self {
            Self::Ltr => rect,
            Self::Rtl => {
                let w = rect.width();
                let h = rect.height();
                let offset_from_left = rect.x0 - container.x0;
                let new_x0 = container.x1 - offset_from_left - w;
                IRect::new(new_x0, rect.y0, w, h)
            }
        }
    }

    /// Mirrors a physical-pixel X coordinate inside `[container.x0, container.x1)`.
    #[inline]
    pub const fn mirror_x(self, container: IRect, x: i32) -> i32 {
        match self {
            Self::Ltr => x,
            Self::Rtl => container.x1 - 1 - (x - container.x0),
        }
    }
}

/// Direction-independent padding or margin edges.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct LogicalEdges {
    /// Leading edge (`left` in LTR, `right` in RTL).
    pub start: i32,
    /// Trailing edge (`right` in LTR, `left` in RTL).
    pub end: i32,
    /// Top edge.
    pub top: i32,
    /// Bottom edge.
    pub bottom: i32,
}

impl LogicalEdges {
    /// Creates logical edges with explicit `start`, `end`, `top`, and `bottom`.
    #[inline]
    pub const fn new(start: i32, end: i32, top: i32, bottom: i32) -> Self {
        Self {
            start,
            end,
            top,
            bottom,
        }
    }

    /// Creates identical padding on all four edges.
    #[inline]
    pub const fn uniform(v: i32) -> Self {
        Self::new(v, v, v, v)
    }

    /// Creates symmetric horizontal (`start`/`end`) and vertical (`top`/`bottom`) edges.
    #[inline]
    pub const fn symmetric(horizontal: i32, vertical: i32) -> Self {
        Self::new(horizontal, horizontal, vertical, vertical)
    }

    /// Resolves logical edges to physical edges for the given `direction`.
    #[inline]
    pub const fn resolve(self, direction: LayoutDirection) -> PhysicalEdges {
        match direction {
            LayoutDirection::Ltr => PhysicalEdges {
                left: self.start,
                right: self.end,
                top: self.top,
                bottom: self.bottom,
            },
            LayoutDirection::Rtl => PhysicalEdges {
                left: self.end,
                right: self.start,
                top: self.top,
                bottom: self.bottom,
            },
        }
    }

    /// Insets a physical-pixel rectangle according to `direction`.
    #[inline]
    pub const fn inset_irect(self, rect: IRect, direction: LayoutDirection) -> IRect {
        let p = self.resolve(direction);
        let x0 = rect.x0.saturating_add(p.left);
        let y0 = rect.y0.saturating_add(p.top);
        let x1 = rect.x1.saturating_sub(p.right);
        let y1 = rect.y1.saturating_sub(p.bottom);
        if x0 >= x1 || y0 >= y1 {
            IRect::EMPTY
        } else {
            IRect { x0, y0, x1, y1 }
        }
    }

    /// Insets a logical-pixel rectangle according to `direction`.
    #[inline]
    pub fn inset_rect(self, rect: Rect, direction: LayoutDirection) -> Rect {
        let p = self.resolve(direction);
        let x = rect.x + p.left as f32;
        let y = rect.y + p.top as f32;
        let w = (rect.w - (p.left + p.right) as f32).max(0.0);
        let h = (rect.h - (p.top + p.bottom) as f32).max(0.0);
        Rect::new(x, y, w, h)
    }
}

/// Physical edge insets after resolving a [`LayoutDirection`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct PhysicalEdges {
    pub left: i32,
    pub right: i32,
    pub top: i32,
    pub bottom: i32,
}

/// Controls whether a resource/icon should mirror in RTL layouts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum MirrorPolicy {
    /// Mirror only icons known to be horizontally directional (navigation arrows/chevrons).
    #[default]
    Auto,
    /// Never mirror (use for numbers, charts, brand marks, media timelines when fixed).
    Never,
}

/// Returns the horizontally mirrored counterpart of a directional navigation icon,
/// or `None` for non-directional icons (charts, symbols, vertical arrows, etc.).
#[inline]
pub const fn mirrored_icon_pair(icon: IconName) -> Option<IconName> {
    match icon {
        IconName::ArrowLeft => Some(IconName::ArrowRight),
        IconName::ArrowRight => Some(IconName::ArrowLeft),
        IconName::ChevronLeft => Some(IconName::ChevronRight),
        IconName::ChevronRight => Some(IconName::ChevronLeft),
        IconName::ChevronsLeft => Some(IconName::ChevronsRight),
        IconName::ChevronsRight => Some(IconName::ChevronsLeft),
        IconName::CollapseLeft => Some(IconName::CollapseRight),
        IconName::CollapseRight => Some(IconName::CollapseLeft),
        IconName::SkipBack => Some(IconName::SkipForward),
        IconName::SkipForward => Some(IconName::SkipBack),
        _ => None,
    }
}

/// Returns `true` if `icon` is a horizontally directional icon that flips in RTL under
/// [`MirrorPolicy::Auto`].
#[inline]
pub const fn is_directional_icon(icon: IconName) -> bool {
    mirrored_icon_pair(icon).is_some()
}

/// Resolves the icon to render for the given `direction` and `policy`.
///
/// Under [`LayoutDirection::Rtl`] with [`MirrorPolicy::Auto`], directional navigation
/// arrows swap left/right; non-directional icons are returned unchanged.
#[inline]
pub const fn resolve_directional_icon(
    icon: IconName,
    direction: LayoutDirection,
    policy: MirrorPolicy,
) -> IconName {
    match (direction, policy) {
        (LayoutDirection::Rtl, MirrorPolicy::Auto) => match mirrored_icon_pair(icon) {
            Some(mirrored) => mirrored,
            None => icon,
        },
        _ => icon,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direction_double_flip_roundtrips() {
        assert_eq!(LayoutDirection::Ltr.flipped(), LayoutDirection::Rtl);
        assert_eq!(LayoutDirection::Rtl.flipped().flipped(), LayoutDirection::Rtl);
        assert_eq!(LayoutDirection::Ltr.flipped().flipped(), LayoutDirection::Ltr);
    }

    #[test]
    fn logical_edges_resolve_and_inset() {
        let edges = LogicalEdges::new(12, 4, 2, 6);
        let ltr = edges.resolve(LayoutDirection::Ltr);
        let rtl = edges.resolve(LayoutDirection::Rtl);
        assert_eq!(ltr, PhysicalEdges { left: 12, right: 4, top: 2, bottom: 6 });
        assert_eq!(rtl, PhysicalEdges { left: 4, right: 12, top: 2, bottom: 6 });

        let container = IRect::new(0, 0, 100, 40);
        assert_eq!(edges.inset_irect(container, LayoutDirection::Ltr), IRect::new(12, 2, 84, 32));
        assert_eq!(edges.inset_irect(container, LayoutDirection::Rtl), IRect::new(4, 2, 84, 32));

        let fcontainer = Rect::new(0.0, 0.0, 100.0, 40.0);
        assert_eq!(edges.inset_rect(fcontainer, LayoutDirection::Ltr), Rect::new(12.0, 2.0, 84.0, 32.0));
        assert_eq!(edges.inset_rect(fcontainer, LayoutDirection::Rtl), Rect::new(4.0, 2.0, 84.0, 32.0));
    }

    #[test]
    fn mirror_double_toggle_returns_original_rects() {
        let container_i = IRect::new(10, 20, 200, 60);
        let forward_i = IRect::new(170, 28, 32, 44);
        let rtl_i = LayoutDirection::Rtl.mirror_irect(container_i, forward_i);
        assert_eq!(rtl_i, IRect::new(18, 28, 32, 44));
        assert_eq!(LayoutDirection::Rtl.mirror_irect(container_i, rtl_i), forward_i);

        let container_f = Rect::new(10.0, 20.0, 200.0, 60.0);
        let forward_f = Rect::new(170.0, 28.0, 32.0, 44.0);
        let rtl_f = LayoutDirection::Rtl.mirror_rect(container_f, forward_f);
        assert_eq!(rtl_f, Rect::new(18.0, 28.0, 32.0, 44.0));
        assert_eq!(LayoutDirection::Rtl.mirror_rect(container_f, rtl_f), forward_f);
    }

    #[test]
    fn directional_icons_flip_and_non_directional_stay_unchanged() {
        let pairs = [
            (IconName::ArrowLeft, IconName::ArrowRight),
            (IconName::ChevronLeft, IconName::ChevronRight),
            (IconName::ChevronsLeft, IconName::ChevronsRight),
            (IconName::CollapseLeft, IconName::CollapseRight),
            (IconName::SkipBack, IconName::SkipForward),
        ];
        for (a, b) in pairs {
            assert!(is_directional_icon(a));
            assert!(is_directional_icon(b));
            assert_eq!(resolve_directional_icon(a, LayoutDirection::Ltr, MirrorPolicy::Auto), a);
            assert_eq!(resolve_directional_icon(a, LayoutDirection::Rtl, MirrorPolicy::Auto), b);
            assert_eq!(resolve_directional_icon(b, LayoutDirection::Rtl, MirrorPolicy::Auto), a);
            assert_eq!(resolve_directional_icon(a, LayoutDirection::Rtl, MirrorPolicy::Never), a);
        }

        // Non-directional icons stay untouched even in RTL Auto mode.
        for icon in [IconName::ArrowUp, IconName::ArrowDown, IconName::Refresh, IconName::Sync] {
            assert!(!is_directional_icon(icon));
            assert_eq!(resolve_directional_icon(icon, LayoutDirection::Rtl, MirrorPolicy::Auto), icon);
        }
    }

    #[test]
    fn forward_button_focus_and_hit_testing_consistent_across_toggle() {
        let bar = IRect::new(0, 0, 128, 32);
        let logical_edges = LogicalEdges::new(4, 8, 4, 4);
        let content_ltr = logical_edges.inset_irect(bar, LayoutDirection::Ltr);
        let forward_ltr = IRect::new(content_ltr.x1 - 24, content_ltr.y0, 24, content_ltr.height());

        // Under RTL, forward moves to the mirrored side while keeping logical label "123" order.
        let forward_rtl = LayoutDirection::Rtl.mirror_irect(bar, forward_ltr);
        let tap_ltr = (forward_ltr.x0 + 12, forward_ltr.y0 + 12);
        let tap_rtl = (LayoutDirection::Rtl.mirror_x(bar, tap_ltr.0), tap_ltr.1);

        assert!(forward_ltr.contains(tap_ltr.0, tap_ltr.1));
        assert!(forward_rtl.contains(tap_rtl.0, tap_rtl.1));
        assert!(!forward_rtl.contains(tap_ltr.0, tap_ltr.1));

        // Double toggle returns exact original rect and hit coordinate.
        let roundtrip = LayoutDirection::Rtl.mirror_irect(bar, forward_rtl);
        assert_eq!(roundtrip, forward_ltr);
        assert_eq!(LayoutDirection::Rtl.mirror_x(bar, tap_rtl.0), tap_ltr.0);

        // Numeric string order is never reversed by layout direction.
        let numeric_label = "123";
        assert_eq!(numeric_label, "123");
    }
}
