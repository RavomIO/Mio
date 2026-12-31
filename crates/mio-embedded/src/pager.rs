//! Read-only pager gesture state separating preview position, predicted target,
//! and settled page confirmation.
//!
//! Inspired by Compose Pager's `currentPage` / `targetPage` / `settledPage`
//! split so indicators can follow the finger, resource preloaders can watch
//! `target_page`, and business entry events fire only once after settling.

use crate::motion::Q16_ONE;

/// Read-only snapshot of pager transition state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct PagerSnapshot {
    /// Closest page to the live gesture position (for page indicators).
    pub current_page: usize,
    /// Predicted destination page (for resource preloading).
    pub target_page: usize,
    /// Last confirmed page (for saved state and business logic).
    pub settled_page: usize,
    /// Signed drag offset in Q16 pages relative to `settled_page`.
    pub offset_q16: i32,
    /// Whether a drag gesture is currently active.
    pub is_dragging: bool,
    /// Monotonic transition token used to reject stale targets.
    pub generation: u32,
}

/// Event emitted when a pager gesture settles on a new page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum PagerEvent {
    /// Fired exactly once when the pager settles on a page different from
    /// the previously settled page.
    PageEntered { page: usize, generation: u32 },
}

/// Zero-heap, `#![no_std]` pager gesture state tracker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct PagerState {
    page_count: usize,
    current_page: usize,
    target_page: usize,
    settled_page: usize,
    offset_q16: i32,
    is_dragging: bool,
    generation: u32,
}

impl PagerState {
    /// Creates a new pager state with `page_count` pages starting at `initial_page`.
    ///
    /// If `page_count == 0`, all page indices are `0`. Otherwise `initial_page`
    /// is clamped to `page_count - 1`.
    pub const fn new(page_count: usize, initial_page: usize) -> Self {
        let clamped = clamp_page(initial_page, page_count);
        Self {
            page_count,
            current_page: clamped,
            target_page: clamped,
            settled_page: clamped,
            offset_q16: 0,
            is_dragging: false,
            generation: 0,
        }
    }

    /// Returns a read-only snapshot of the current transition state.
    #[inline]
    pub const fn snapshot(&self) -> PagerSnapshot {
        PagerSnapshot {
            current_page: self.current_page,
            target_page: self.target_page,
            settled_page: self.settled_page,
            offset_q16: self.offset_q16,
            is_dragging: self.is_dragging,
            generation: self.generation,
        }
    }

    /// Total number of pages.
    #[inline]
    pub const fn page_count(&self) -> usize {
        self.page_count
    }

    /// Closest page to the current gesture position.
    #[inline]
    pub const fn current_page(&self) -> usize {
        self.current_page
    }

    /// Predicted destination page.
    #[inline]
    pub const fn target_page(&self) -> usize {
        self.target_page
    }

    /// Last confirmed/settled page.
    #[inline]
    pub const fn settled_page(&self) -> usize {
        self.settled_page
    }

    /// Whether a drag gesture is currently active.
    #[inline]
    pub const fn is_dragging(&self) -> bool {
        self.is_dragging
    }

    /// Current monotonic generation token.
    #[inline]
    pub const fn generation(&self) -> u32 {
        self.generation
    }

    /// Starts a new drag gesture and returns its generation token.
    ///
    /// Any earlier generation tokens become stale and will be ignored by
    /// [`Self::predict_target`] and [`Self::settle`].
    pub fn begin_drag(&mut self) -> u32 {
        self.generation = self.generation.wrapping_add(1);
        self.is_dragging = true;
        self.offset_q16 = 0;
        self.current_page = self.settled_page;
        self.target_page = self.settled_page;
        self.generation
    }

    /// Updates the live drag offset (in Q16 pages relative to `settled_page`).
    ///
    /// `current_page` rounds to the nearest page, while `target_page` looks
    /// ahead in the direction of motion so resources can be preloaded early.
    /// `settled_page` is never modified during a drag.
    pub fn update_drag(&mut self, offset_q16: i32) {
        if !self.is_dragging {
            return;
        }
        self.offset_q16 = offset_q16;
        self.current_page = nearest_page_q16(self.settled_page, offset_q16, self.page_count);
        self.target_page = predicted_target_q16(self.settled_page, offset_q16, self.page_count);
    }

    /// Overrides the predicted `target_page` if `generation` matches the active
    /// gesture. Returns `false` if the token is stale.
    pub fn predict_target(&mut self, target_page: usize, generation: u32) -> bool {
        if generation != self.generation {
            return false;
        }
        self.target_page = clamp_page(target_page, self.page_count);
        true
    }

    /// Cancels the active drag and snaps preview state back to `settled_page`.
    ///
    /// Emits no page-entry event and advances the generation token so stale
    /// completions from the cancelled gesture cannot commit later.
    pub fn cancel_drag(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.is_dragging = false;
        self.offset_q16 = 0;
        self.current_page = self.settled_page;
        self.target_page = self.settled_page;
    }

    /// Attempts to settle the pager on `final_page` for the given `generation`.
    ///
    /// - Stale `generation` tokens are ignored and return `None` without
    ///   modifying `settled_page`.
    /// - If `final_page` differs from the previous `settled_page`, updates
    ///   `settled_page` and returns `Some(PagerEvent::PageEntered { .. })` once.
    /// - Settling on the already-settled page returns `None`.
    pub fn settle(&mut self, final_page: usize, generation: u32) -> Option<PagerEvent> {
        if generation != self.generation {
            return None;
        }
        let target = clamp_page(final_page, self.page_count);
        let prev = self.settled_page;
        let next_gen = self.generation.wrapping_add(1);
        self.generation = next_gen;
        self.is_dragging = false;
        self.offset_q16 = 0;
        self.current_page = target;
        self.target_page = target;
        self.settled_page = target;
        if target != prev {
            Some(PagerEvent::PageEntered {
                page: target,
                generation: next_gen,
            })
        } else {
            None
        }
    }
}

#[inline]
const fn clamp_page(page: usize, page_count: usize) -> usize {
    if page_count == 0 {
        0
    } else if page >= page_count {
        page_count - 1
    } else {
        page
    }
}

#[inline]
fn nearest_page_q16(base: usize, offset_q16: i32, page_count: usize) -> usize {
    if page_count == 0 {
        return 0;
    }
    let half = (Q16_ONE / 2) as i64;
    let one = Q16_ONE as i64;
    let off = offset_q16 as i64;
    let delta = if off >= 0 {
        (off + half) / one
    } else {
        (off - half) / one
    };
    let max_idx = (page_count - 1) as i64;
    (base as i64).saturating_add(delta).clamp(0, max_idx) as usize
}

#[inline]
fn predicted_target_q16(base: usize, offset_q16: i32, page_count: usize) -> usize {
    if page_count == 0 {
        return 0;
    }
    let one = Q16_ONE as i64;
    let off = offset_q16 as i64;
    let delta = if off > 0 {
        (off + one - 1) / one
    } else if off < 0 {
        (off - one + 1) / one
    } else {
        0
    };
    let max_idx = (page_count - 1) as i64;
    (base as i64).saturating_add(delta).clamp(0, max_idx) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: i32 = Q16_ONE as i32;

    #[test]
    fn drag_past_half_then_cancel_emits_zero_commits() {
        let mut pager = PagerState::new(4, 0);
        let token = pager.begin_drag();

        // Drag 0.7 pages forward (past half): current=1, target=1, settled=0.
        pager.update_drag((ONE * 7) / 10);
        let mid = pager.snapshot();
        assert_eq!((mid.current_page, mid.target_page, mid.settled_page), (1, 1, 0));
        assert!(mid.is_dragging);

        // Cancel drag: snaps back to page 0, zero commit.
        pager.cancel_drag();
        let after = pager.snapshot();
        assert_eq!((after.current_page, after.target_page, after.settled_page), (0, 0, 0));
        assert!(!after.is_dragging);

        // Late settle from cancelled gesture must be ignored.
        assert_eq!(pager.settle(1, token), None);
        assert_eq!(pager.settled_page(), 0);
    }

    #[test]
    fn fast_reverse_invalidates_stale_target_and_commits_once() {
        let mut pager = PagerState::new(5, 2);

        // Gesture 1: drag forward toward page 3.
        let g1 = pager.begin_drag();
        pager.update_drag(ONE * 6 / 10);
        assert_eq!((pager.current_page(), pager.target_page(), pager.settled_page()), (3, 3, 2));

        // Gesture 2: fast reverse before g1 settles.
        let g2 = pager.begin_drag();
        assert_ne!(g1, g2);
        pager.update_drag(-ONE * 8 / 10);
        assert_eq!((pager.current_page(), pager.target_page(), pager.settled_page()), (1, 1, 2));

        // Stale prediction or settle from g1 must be ignored.
        assert!(!pager.predict_target(4, g1));
        assert_eq!(pager.settle(3, g1), None);
        assert_eq!(pager.target_page(), 1);
        assert_eq!(pager.settled_page(), 2);

        // Settle g2 on page 1: emits PageEntered exactly once.
        let ev = pager.settle(1, g2);
        assert!(matches!(ev, Some(PagerEvent::PageEntered { page: 1, .. })));
        assert_eq!((pager.current_page(), pager.target_page(), pager.settled_page()), (1, 1, 1));

        // Re-settling with old g2 or same page emits nothing.
        assert_eq!(pager.settle(1, g2), None);
        let g3 = pager.begin_drag();
        assert_eq!(pager.settle(1, g3), None);
    }

    #[test]
    fn multi_page_swipe_tracks_full_state_sequence() {
        let mut pager = PagerState::new(6, 0);
        let token = pager.begin_drag();

        let steps = [
            (ONE / 4, 0, 1, 0),          // 0.25 pages: still closest to 0, target 1
            ((ONE * 3) / 4, 1, 1, 0),    // 0.75 pages: closest 1, target 1
            ((ONE * 16) / 10, 2, 2, 0),  // 1.60 pages: closest 2, target 2
            ((ONE * 22) / 10, 2, 3, 0),  // 2.20 pages: closest 2, target 3
            ((ONE * 28) / 10, 3, 3, 0),  // 2.80 pages: closest 3, target 3
        ];

        for (offset, exp_cur, exp_tgt, exp_set) in steps {
            pager.update_drag(offset);
            let s = pager.snapshot();
            assert_eq!(
                (s.current_page, s.target_page, s.settled_page),
                (exp_cur, exp_tgt, exp_set)
            );
        }

        let ev = pager.settle(3, token);
        assert!(matches!(ev, Some(PagerEvent::PageEntered { page: 3, .. })));
        assert_eq!((pager.current_page(), pager.target_page(), pager.settled_page()), (3, 3, 3));
    }
}
