//! Typed cross-widget drag-and-drop session with a press-to-drag threshold,
//! target acceptance callback, explicit commit phase, and preview damage tracking.
//!
//! Designed for `#![no_std]` and zero-heap environments: applications supply a
//! small `Copy + Eq` widget/resource key `K` and a `Copy` payload enum `P`
//! instead of heap-allocated dynamic objects.

use crate::IRect;

/// Default movement threshold (in physical pixels, Manhattan or Chebyshev)
/// required before a pending press becomes an active drag carrying payload.
pub const DEFAULT_DRAG_THRESHOLD: i32 = 6;

/// Committed drop action emitted exactly once when a valid drag is released
/// over an accepting target inside bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct DropCommit<K, P> {
    pub source: K,
    pub target: K,
    pub payload: P,
    pub pointer: (i32, i32),
}

/// Current state of a [`DragSession`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum DragState<K, P> {
    /// No active press or drag.
    #[default]
    Idle,
    /// Pointer is down on `source`, but movement has not yet exceeded the drag threshold.
    /// No payload is exposed to targets while pending.
    Pending {
        source: K,
        origin: (i32, i32),
        pointer: (i32, i32),
        payload: P,
    },
    /// Pointer has crossed the drag threshold and is actively dragging `payload`.
    Dragging {
        source: K,
        origin: (i32, i32),
        pointer: (i32, i32),
        payload: P,
        hover_target: Option<K>,
        hover_accepted: bool,
        preview_rect: Option<IRect>,
    },
}

/// Outcome returned by [`DragSession`] input transitions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum DragOutcome<K, P> {
    /// No state transition produced an action (for example, moving while idle or still within threshold).
    None,
    /// Released before crossing the drag threshold; treat as a normal click on `source`.
    Click { source: K, pointer: (i32, i32) },
    /// Drag threshold was just crossed; `payload` is now active.
    Started {
        source: K,
        payload: P,
        pointer: (i32, i32),
        preview_dirty: Option<IRect>,
    },
    /// Active drag moved; `preview_dirty` covers both the previous and new preview rects.
    Moved {
        source: K,
        pointer: (i32, i32),
        target: Option<K>,
        accepted: bool,
        preview_dirty: Option<IRect>,
    },
    /// Released inside bounds over an accepting target; commit once and clear preview.
    Commit {
        commit: DropCommit<K, P>,
        preview_dirty: Option<IRect>,
    },
    /// Drag was cancelled (out-of-bounds, rejected target, explicit cancel, or source removed).
    Cancelled {
        source: K,
        preview_dirty: Option<IRect>,
    },
}

/// Zero-heap drag-and-drop state machine for cross-widget typed payloads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct DragSession<K, P> {
    threshold: i32,
    state: DragState<K, P>,
}

impl<K, P> Default for DragSession<K, P> {
    fn default() -> Self {
        Self::new(DEFAULT_DRAG_THRESHOLD)
    }
}

impl<K, P> DragSession<K, P> {
    /// Creates a new idle drag session with the given threshold in pixels.
    #[inline]
    pub const fn new(threshold: i32) -> Self {
        let threshold = if threshold < 0 { 0 } else { threshold };
        Self {
            threshold,
            state: DragState::Idle,
        }
    }

    /// Returns the configured drag threshold in pixels.
    #[inline]
    pub const fn threshold(&self) -> i32 {
        self.threshold
    }

    /// Returns the current drag state.
    #[inline]
    pub const fn state(&self) -> &DragState<K, P> {
        &self.state
    }

    /// Returns `true` when there is no pending press or active drag.
    #[inline]
    pub const fn is_idle(&self) -> bool {
        matches!(self.state, DragState::Idle)
    }

    /// Returns `true` only when the drag threshold has been crossed.
    #[inline]
    pub const fn is_dragging(&self) -> bool {
        matches!(self.state, DragState::Dragging { .. })
    }

    /// Returns the current drag preview rectangle, if actively dragging.
    #[inline]
    pub const fn preview_rect(&self) -> Option<IRect> {
        match self.state {
            DragState::Dragging { preview_rect, .. } => preview_rect,
            _ => None,
        }
    }
}

impl<K: Copy + Eq, P: Copy> DragSession<K, P> {
    /// Returns the active payload only once dragging has started (never while `Pending`).
    #[inline]
    pub const fn active_payload(&self) -> Option<P> {
        match self.state {
            DragState::Dragging { payload, .. } => Some(payload),
            _ => None,
        }
    }

    /// Begins a pending press on `source` at `pos` with `payload`.
    ///
    /// Payload is not exposed until movement exceeds `threshold`.
    pub fn pointer_down(&mut self, source: K, pos: (i32, i32), payload: P) {
        self.state = DragState::Pending {
            source,
            origin: pos,
            pointer: pos,
            payload,
        };
    }

    /// Advances the session with a pointer move event.
    ///
    /// - If `Pending` and still within `threshold`, returns [`DragOutcome::None`].
    /// - If `Pending` and movement exceeds `threshold`, transitions to `Dragging`
    ///   and returns [`DragOutcome::Started`].
    /// - If `Dragging` and `pos` is outside `bounds` (when provided), cancels and
    ///   returns [`DragOutcome::Cancelled`] with `preview_dirty` covering the old preview.
    /// - Otherwise updates hover target/acceptance and returns [`DragOutcome::Moved`]
    ///   with `preview_dirty` covering the union of previous and new preview rects.
    pub fn pointer_move<F>(
        &mut self,
        pos: (i32, i32),
        bounds: Option<IRect>,
        preview_size: (i32, i32),
        target: Option<K>,
        accept: F,
    ) -> DragOutcome<K, P>
    where
        F: FnOnce(K, &P) -> bool,
    {
        match self.state {
            DragState::Idle => DragOutcome::None,
            DragState::Pending {
                source,
                origin,
                payload,
                ..
            } => {
                if !exceeds_threshold(origin, pos, self.threshold) {
                    self.state = DragState::Pending {
                        source,
                        origin,
                        pointer: pos,
                        payload,
                    };
                    return DragOutcome::None;
                }
                if !in_bounds(pos, bounds) {
                    self.state = DragState::Idle;
                    return DragOutcome::Cancelled {
                        source,
                        preview_dirty: None,
                    };
                }
                let accepted = target.is_some_and(|t| accept(t, &payload));
                let preview = make_preview_rect(pos, preview_size);
                self.state = DragState::Dragging {
                    source,
                    origin,
                    pointer: pos,
                    payload,
                    hover_target: target,
                    hover_accepted: accepted,
                    preview_rect: preview,
                };
                DragOutcome::Started {
                    source,
                    payload,
                    pointer: pos,
                    preview_dirty: preview,
                }
            }
            DragState::Dragging {
                source,
                origin,
                payload,
                preview_rect: old_preview,
                ..
            } => {
                if !in_bounds(pos, bounds) {
                    self.state = DragState::Idle;
                    return DragOutcome::Cancelled {
                        source,
                        preview_dirty: old_preview,
                    };
                }
                let accepted = target.is_some_and(|t| accept(t, &payload));
                let new_preview = make_preview_rect(pos, preview_size);
                let dirty = union_opt(old_preview, new_preview);
                self.state = DragState::Dragging {
                    source,
                    origin,
                    pointer: pos,
                    payload,
                    hover_target: target,
                    hover_accepted: accepted,
                    preview_rect: new_preview,
                };
                DragOutcome::Moved {
                    source,
                    pointer: pos,
                    target,
                    accepted,
                    preview_dirty: dirty,
                }
            }
        }
    }

    /// Completes the press/drag on pointer release.
    ///
    /// - If `Pending`, returns [`DragOutcome::Click`] (no payload commit).
    /// - If `Dragging` and `pos` is inside `bounds` (when provided) over a target
    ///   for which `accept(target, &payload)` returns `true`, resets to `Idle` and
    ///   returns [`DragOutcome::Commit`] exactly once with `preview_dirty`.
    /// - Otherwise resets to `Idle` and returns [`DragOutcome::Cancelled`] with `preview_dirty`.
    pub fn pointer_up<F>(
        &mut self,
        pos: (i32, i32),
        bounds: Option<IRect>,
        target: Option<K>,
        accept: F,
    ) -> DragOutcome<K, P>
    where
        F: FnOnce(K, &P) -> bool,
    {
        let state = core::mem::replace(&mut self.state, DragState::Idle);
        match state {
            DragState::Idle => DragOutcome::None,
            DragState::Pending { source, .. } => DragOutcome::Click {
                source,
                pointer: pos,
            },
            DragState::Dragging {
                source,
                payload,
                preview_rect,
                ..
            } => {
                if in_bounds(pos, bounds)
                    && let Some(t) = target
                    && accept(t, &payload)
                {
                    return DragOutcome::Commit {
                        commit: DropCommit {
                            source,
                            target: t,
                            payload,
                            pointer: pos,
                        },
                        preview_dirty: preview_rect,
                    };
                }
                DragOutcome::Cancelled {
                    source,
                    preview_dirty: preview_rect,
                }
            }
        }
    }

    /// Explicitly cancels any active press or drag and returns the dirty rect
    /// needed to clear the preview (if any).
    pub fn cancel(&mut self) -> Option<IRect> {
        let state = core::mem::replace(&mut self.state, DragState::Idle);
        match state {
            DragState::Dragging { preview_rect, .. } => preview_rect,
            _ => None,
        }
    }

    /// Notifies the session that `source` has been removed from the widget tree.
    ///
    /// If the current pending press or active drag belongs to `source`, it is
    /// cancelled immediately with no commit and returns the preview dirty rect.
    pub fn remove_source(&mut self, source: K) -> Option<IRect> {
        let matches_source = match self.state {
            DragState::Pending { source: s, .. } | DragState::Dragging { source: s, .. } => {
                s == source
            }
            DragState::Idle => false,
        };
        if matches_source {
            self.cancel()
        } else {
            None
        }
    }
}

#[inline]
const fn exceeds_threshold(origin: (i32, i32), pos: (i32, i32), threshold: i32) -> bool {
    let dx = pos.0.saturating_sub(origin.0).unsigned_abs();
    let dy = pos.1.saturating_sub(origin.1).unsigned_abs();
    let t = threshold as u32;
    dx > t || dy > t
}

#[inline]
const fn in_bounds(pos: (i32, i32), bounds: Option<IRect>) -> bool {
    match bounds {
        Some(r) => pos.0 >= r.x0 && pos.0 < r.x1 && pos.1 >= r.y0 && pos.1 < r.y1,
        None => true,
    }
}

#[inline]
const fn make_preview_rect(pos: (i32, i32), size: (i32, i32)) -> Option<IRect> {
    if size.0 <= 0 || size.1 <= 0 {
        None
    } else {
        Some(IRect::new(pos.0, pos.1, size.0, size.1))
    }
}

#[inline]
fn union_opt(a: Option<IRect>, b: Option<IRect>) -> Option<IRect> {
    match (a, b) {
        (Some(r1), Some(r2)) => Some(IRect {
            x0: r1.x0.min(r2.x0),
            y0: r1.y0.min(r2.y0),
            x1: r1.x1.max(r2.x1),
            y1: r1.y1.max(r2.y1),
        }),
        (Some(r), None) | (None, Some(r)) => Some(r),
        (None, None) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum WidgetKey {
        SwatchRed,
        LightZone,
        TextBox,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Payload {
        Color(u16),
        LabelId(u8),
    }

    fn accept_color_on_light(target: WidgetKey, payload: &Payload) -> bool {
        matches!((target, payload), (WidgetKey::LightZone, Payload::Color(_)))
    }

    #[test]
    fn within_threshold_is_click_and_no_payload_exposed() {
        let mut s = DragSession::new(6);
        let bounds = Some(IRect::new(0, 0, 128, 64));
        s.pointer_down(WidgetKey::SwatchRed, (10, 10), Payload::Color(0xF800));
        assert!(!s.is_dragging());
        assert_eq!(s.active_payload(), None);
        assert_eq!(s.preview_rect(), None);

        let moved = s.pointer_move(
            (15, 16),
            bounds,
            (12, 12),
            Some(WidgetKey::LightZone),
            accept_color_on_light,
        );
        assert_eq!(moved, DragOutcome::None);
        assert_eq!(s.active_payload(), None);

        let up = s.pointer_up(
            (15, 16),
            bounds,
            Some(WidgetKey::LightZone),
            accept_color_on_light,
        );
        assert_eq!(
            up,
            DragOutcome::Click {
                source: WidgetKey::SwatchRed,
                pointer: (15, 16),
            }
        );
        assert!(s.is_idle());
    }

    #[test]
    fn valid_drop_commits_once_and_clears_preview() {
        let mut s = DragSession::new(4);
        let bounds = Some(IRect::new(0, 0, 128, 64));
        s.pointer_down(WidgetKey::SwatchRed, (10, 10), Payload::Color(0xF800));

        let started = s.pointer_move(
            (20, 10),
            bounds,
            (10, 10),
            Some(WidgetKey::LightZone),
            accept_color_on_light,
        );
        assert_eq!(
            started,
            DragOutcome::Started {
                source: WidgetKey::SwatchRed,
                payload: Payload::Color(0xF800),
                pointer: (20, 10),
                preview_dirty: Some(IRect::new(20, 10, 10, 10)),
            }
        );
        assert_eq!(s.active_payload(), Some(Payload::Color(0xF800)));

        let moved = s.pointer_move(
            (40, 20),
            bounds,
            (10, 10),
            Some(WidgetKey::LightZone),
            accept_color_on_light,
        );
        assert_eq!(
            moved,
            DragOutcome::Moved {
                source: WidgetKey::SwatchRed,
                pointer: (40, 20),
                target: Some(WidgetKey::LightZone),
                accepted: true,
                preview_dirty: Some(IRect {
                    x0: 20,
                    y0: 10,
                    x1: 50,
                    y1: 30,
                }),
            }
        );

        let up = s.pointer_up(
            (40, 20),
            bounds,
            Some(WidgetKey::LightZone),
            accept_color_on_light,
        );
        assert_eq!(
            up,
            DragOutcome::Commit {
                commit: DropCommit {
                    source: WidgetKey::SwatchRed,
                    target: WidgetKey::LightZone,
                    payload: Payload::Color(0xF800),
                    pointer: (40, 20),
                },
                preview_dirty: Some(IRect::new(40, 20, 10, 10)),
            }
        );
        assert!(s.is_idle());
        assert_eq!(s.preview_rect(), None);

        // Second release cannot commit again.
        let second = s.pointer_up(
            (40, 20),
            bounds,
            Some(WidgetKey::LightZone),
            accept_color_on_light,
        );
        assert_eq!(second, DragOutcome::None);
    }

    #[test]
    fn rejected_target_and_out_of_bounds_do_not_commit() {
        let mut s = DragSession::new(4);
        let bounds = Some(IRect::new(0, 0, 128, 64));

        // Rejected payload/target pair
        s.pointer_down(WidgetKey::SwatchRed, (10, 10), Payload::LabelId(1));
        let _ = s.pointer_move(
            (25, 10),
            bounds,
            (8, 8),
            Some(WidgetKey::LightZone),
            accept_color_on_light,
        );
        let up = s.pointer_up(
            (25, 10),
            bounds,
            Some(WidgetKey::LightZone),
            accept_color_on_light,
        );
        assert_eq!(
            up,
            DragOutcome::Cancelled {
                source: WidgetKey::SwatchRed,
                preview_dirty: Some(IRect::new(25, 10, 8, 8)),
            }
        );
        assert!(s.is_idle());

        // Out-of-bounds during drag cancels and returns old preview dirty rect
        s.pointer_down(WidgetKey::SwatchRed, (10, 10), Payload::Color(0x07E0));
        let _ = s.pointer_move(
            (20, 10),
            bounds,
            (8, 8),
            Some(WidgetKey::TextBox),
            accept_color_on_light,
        );
        let oob = s.pointer_move(
            (200, 10),
            bounds,
            (8, 8),
            Some(WidgetKey::LightZone),
            accept_color_on_light,
        );
        assert_eq!(
            oob,
            DragOutcome::Cancelled {
                source: WidgetKey::SwatchRed,
                preview_dirty: Some(IRect::new(20, 10, 8, 8)),
            }
        );
        assert!(s.is_idle());
        assert_eq!(s.preview_rect(), None);
    }

    #[test]
    fn cancel_and_remove_source_clear_preview_without_commit() {
        let mut s = DragSession::new(4);
        let bounds = Some(IRect::new(0, 0, 128, 64));

        s.pointer_down(WidgetKey::SwatchRed, (10, 10), Payload::Color(0x001F));
        let _ = s.pointer_move(
            (20, 10),
            bounds,
            (6, 6),
            Some(WidgetKey::LightZone),
            accept_color_on_light,
        );
        let dirty = s.cancel();
        assert_eq!(dirty, Some(IRect::new(20, 10, 6, 6)));
        assert!(s.is_idle());

        // Removing unrelated source does not cancel active drag
        s.pointer_down(WidgetKey::SwatchRed, (10, 10), Payload::Color(0x001F));
        let _ = s.pointer_move(
            (20, 10),
            bounds,
            (6, 6),
            Some(WidgetKey::LightZone),
            accept_color_on_light,
        );
        assert_eq!(s.remove_source(WidgetKey::TextBox), None);
        assert!(s.is_dragging());

        // Removing active source cancels and returns preview dirty rect
        assert_eq!(
            s.remove_source(WidgetKey::SwatchRed),
            Some(IRect::new(20, 10, 6, 6))
        );
        assert!(s.is_idle());
        assert_eq!(s.preview_rect(), None);
    }
}
