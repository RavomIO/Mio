//! Spatial directional navigation for irregular widget grids.
//!
//! Selects the next focusable target using actual pixel rectangles, half-plane
//! filtering, and cross-axis overlap. All operations are `#![no_std]`, zero-heap,
//! and deterministic.

use crate::IRect;

/// Cardinal navigation direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum NavDirection {
    /// Move toward smaller `y`.
    Up,
    /// Move toward larger `y`.
    Down,
    /// Move toward smaller `x`.
    Left,
    /// Move toward larger `x`.
    Right,
}

/// Behavior when no eligible target exists in the requested half-plane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum EdgePolicy {
    /// Return `None` when reaching an edge.
    #[default]
    Stop,
    /// Wrap around to the opposite extreme along the navigation axis.
    Wrap,
}

/// A navigable item described by its bounding rectangle and focusability flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct NavItem {
    /// Stable unique identifier.
    pub id: u32,
    /// Actual rendered rectangle in physical pixels.
    pub rect: IRect,
    /// Optional container id for nested container scoping.
    pub container: Option<u32>,
    /// Whether the item accepts focus.
    pub focusable: bool,
    /// Whether the item is currently visible.
    pub visible: bool,
    /// Whether the item is disabled.
    pub disabled: bool,
}

impl NavItem {
    /// Returns `true` if this item can receive focus via directional navigation.
    #[inline]
    pub const fn is_eligible(self) -> bool {
        self.focusable && self.visible && !self.disabled && !self.rect.is_empty()
    }
}

/// Outcome of a single directional navigation query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct NavResult {
    /// Selected target id, or `None` if no eligible target was found.
    pub target: Option<u32>,
    /// Number of candidate entries inspected during this query.
    pub checked: usize,
}

/// Center coordinates multiplied by 2 to stay exact in integer arithmetic.
#[inline]
const fn center2(r: IRect) -> (i64, i64) {
    (r.x0 as i64 + r.x1 as i64, r.y0 as i64 + r.y1 as i64)
}

#[inline]
fn span_overlap(a0: i32, a1: i32, b0: i32, b1: i32) -> i64 {
    let lo = a0.max(b0) as i64;
    let hi = a1.min(b1) as i64;
    (hi - lo).max(0)
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Score {
    /// `0` when cross-axis overlap > 0, `1` otherwise.
    no_overlap: u8,
    /// Distance along the navigation axis (smaller is better).
    primary_dist: i64,
    /// Negative cross-axis overlap (larger overlap is better).
    neg_overlap: i64,
    /// Perpendicular distance between centers (smaller is better).
    cross_dist: i64,
    /// Deterministic tie-breaker.
    id: u32,
}

fn score_candidate(cur: IRect, cand: IRect, id: u32, dir: NavDirection) -> Option<Score> {
    let (cur_cx, cur_cy) = center2(cur);
    let (cand_cx, cand_cy) = center2(cand);

    let (primary_delta, cross_overlap, cross_dist) = match dir {
        NavDirection::Right => (
            cand_cx - cur_cx,
            span_overlap(cur.y0, cur.y1, cand.y0, cand.y1),
            (cand_cy - cur_cy).abs(),
        ),
        NavDirection::Left => (
            cur_cx - cand_cx,
            span_overlap(cur.y0, cur.y1, cand.y0, cand.y1),
            (cand_cy - cur_cy).abs(),
        ),
        NavDirection::Down => (
            cand_cy - cur_cy,
            span_overlap(cur.x0, cur.x1, cand.x0, cand.x1),
            (cand_cx - cur_cx).abs(),
        ),
        NavDirection::Up => (
            cur_cy - cand_cy,
            span_overlap(cur.x0, cur.x1, cand.x0, cand.x1),
            (cand_cx - cur_cx).abs(),
        ),
    };

    if primary_delta <= 0 {
        return None;
    }

    Some(Score {
        no_overlap: if cross_overlap > 0 { 0 } else { 1 },
        primary_dist: primary_delta,
        neg_overlap: -cross_overlap,
        cross_dist,
        id,
    })
}

fn wrap_score(cur: IRect, cand: IRect, id: u32, dir: NavDirection) -> Score {
    let (cur_cx, cur_cy) = center2(cur);
    let (cand_cx, cand_cy) = center2(cand);

    let (extreme_key, cross_overlap, cross_dist) = match dir {
        NavDirection::Right => (
            cand_cx,
            span_overlap(cur.y0, cur.y1, cand.y0, cand.y1),
            (cand_cy - cur_cy).abs(),
        ),
        NavDirection::Left => (
            -cand_cx,
            span_overlap(cur.y0, cur.y1, cand.y0, cand.y1),
            (cand_cy - cur_cy).abs(),
        ),
        NavDirection::Down => (
            cand_cy,
            span_overlap(cur.x0, cur.x1, cand.x0, cand.x1),
            (cand_cx - cur_cx).abs(),
        ),
        NavDirection::Up => (
            -cand_cy,
            span_overlap(cur.x0, cur.x1, cand.x0, cand.x1),
            (cand_cx - cur_cx).abs(),
        ),
    };

    Score {
        no_overlap: if cross_overlap > 0 { 0 } else { 1 },
        primary_dist: extreme_key,
        neg_overlap: -cross_overlap,
        cross_dist,
        id,
    }
}

/// Finds the next focusable item from `current_id` in `dir`.
///
/// Candidates are restricted to the same `container` as `current_id` and must
/// be `focusable`, `visible`, not `disabled`, and have a non-empty `rect`.
/// Ties are broken deterministically by cross-axis overlap, primary distance,
/// perpendicular distance, and finally `id`.
pub fn navigate(
    items: &[NavItem],
    current_id: u32,
    dir: NavDirection,
    edge: EdgePolicy,
) -> NavResult {
    let Some(current) = items.iter().copied().find(|item| item.id == current_id) else {
        return NavResult {
            target: None,
            checked: 0,
        };
    };

    let mut checked = 0usize;
    let mut best: Option<(Score, u32)> = None;

    for &item in items {
        if item.id == current.id {
            continue;
        }
        checked += 1;
        if !item.is_eligible() || item.container != current.container {
            continue;
        }
        if let Some(score) = score_candidate(current.rect, item.rect, item.id, dir)
            && best.is_none_or(|(best_score, _)| score < best_score)
        {
            best = Some((score, item.id));
        }
    }

    if let Some((_, target)) = best {
        return NavResult {
            target: Some(target),
            checked,
        };
    }

    if edge == EdgePolicy::Wrap {
        let mut wrap_best: Option<(Score, u32)> = None;
        for &item in items {
            if item.id == current.id {
                continue;
            }
            checked += 1;
            if !item.is_eligible() || item.container != current.container {
                continue;
            }
            let score = wrap_score(current.rect, item.rect, item.id, dir);
            if wrap_best.is_none_or(|(best_score, _)| score < best_score) {
                wrap_best = Some((score, item.id));
            }
        }
        return NavResult {
            target: wrap_best.map(|(_, id)| id),
            checked,
        };
    }

    NavResult {
        target: None,
        checked,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: u32, x: i32, y: i32, w: i32, h: i32) -> NavItem {
        NavItem {
            id,
            rect: IRect::new(x, y, w, h),
            container: None,
            focusable: true,
            visible: true,
            disabled: false,
        }
    }

    #[test]
    fn spanning_grid_and_disabled_and_holes() {
        // Layout:
        // [ 1 (span 2)      ] [ 2 ]
        // [ 3 ] [ 4 disabled] [ 5 ]
        // [ 6 ] [ hole      ] [ 7 ]
        let items = [
            item(1, 0, 0, 100, 40),
            item(2, 110, 0, 45, 40),
            item(3, 0, 50, 45, 40),
            NavItem {
                disabled: true,
                ..item(4, 55, 50, 45, 40)
            },
            item(5, 110, 50, 45, 40),
            item(6, 0, 100, 45, 40),
            item(7, 110, 100, 45, 40),
        ];

        // From spanning item 1 -> Right goes to 2.
        let r = navigate(&items, 1, NavDirection::Right, EdgePolicy::Stop);
        assert_eq!(r.target, Some(2));
        assert_eq!(r.checked, items.len() - 1);

        // From 3 -> Right skips disabled 4 and lands on 5.
        assert_eq!(
            navigate(&items, 3, NavDirection::Right, EdgePolicy::Stop).target,
            Some(5)
        );

        // From 6 -> Right skips empty hole and lands on 7.
        assert_eq!(
            navigate(&items, 6, NavDirection::Right, EdgePolicy::Stop).target,
            Some(7)
        );

        // Invisible items are never selected.
        let mut with_hidden = items;
        with_hidden[1].visible = false;
        assert_eq!(
            navigate(&with_hidden, 1, NavDirection::Right, EdgePolicy::Stop).target,
            Some(5)
        );
    }

    #[test]
    fn nested_container_scoping_and_edge_policy() {
        let items = [
            NavItem {
                container: Some(10),
                ..item(1, 0, 0, 40, 40)
            },
            NavItem {
                container: Some(10),
                ..item(2, 50, 0, 40, 40)
            },
            NavItem {
                container: Some(20),
                ..item(3, 100, 0, 40, 40)
            },
        ];

        // Stop at container boundary.
        let stop = navigate(&items, 2, NavDirection::Right, EdgePolicy::Stop);
        assert_eq!(stop.target, None);
        assert_eq!(stop.checked, 2);

        // Wrap inside container boundary (does not jump to container 20).
        let wrap = navigate(&items, 2, NavDirection::Right, EdgePolicy::Wrap);
        assert_eq!(wrap.target, Some(1));
        assert_eq!(wrap.checked, 4);
    }

    #[test]
    fn portrait_to_landscape_reflow_changes_path() {
        // Portrait: 1 above 2.
        let portrait = [item(1, 0, 0, 80, 40), item(2, 0, 50, 80, 40)];
        assert_eq!(
            navigate(&portrait, 1, NavDirection::Down, EdgePolicy::Stop).target,
            Some(2)
        );
        assert_eq!(
            navigate(&portrait, 1, NavDirection::Right, EdgePolicy::Stop).target,
            None
        );

        // Landscape reflow: 1 left of 2.
        let landscape = [item(1, 0, 0, 80, 40), item(2, 90, 0, 80, 40)];
        assert_eq!(
            navigate(&landscape, 1, NavDirection::Right, EdgePolicy::Stop).target,
            Some(2)
        );
        assert_eq!(
            navigate(&landscape, 1, NavDirection::Down, EdgePolicy::Stop).target,
            None
        );
    }

    #[test]
    fn deterministic_tie_breaking_and_repeat_calls() {
        // 2 and 3 are equidistant to the right of 1 with equal overlap.
        let items = [
            item(1, 0, 0, 40, 40),
            item(3, 60, 0, 40, 40),
            item(2, 60, 0, 40, 40),
        ];
        let first = navigate(&items, 1, NavDirection::Right, EdgePolicy::Stop);
        let second = navigate(&items, 1, NavDirection::Right, EdgePolicy::Stop);
        assert_eq!(first, second);
        assert_eq!(first.target, Some(2));
        assert_eq!(first.checked, 2);
    }
}
