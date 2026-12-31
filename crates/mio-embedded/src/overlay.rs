//! `#![no_std]` zero-heap overlay back-button dispatch bound by input sequence and layer generation.
//!
//! Ensures a single Back / Escape input event can close **at most one** overlay—specifically
//! the topmost layer that existed when the event occurred. If closing that layer synchronously
//! opens a new overlay (such as a confirmation dialog), the new layer has a newer [`OverlayId`]
//! and will never consume the same event.

/// Default fixed capacity for [`OverlayStack`].
pub const MAX_OVERLAYS: usize = 8;

/// Monotonic generation identifier assigned to each pushed overlay layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct OverlayId(pub u32);

/// A Back / Escape request captured at a specific input sequence number and bound to the
/// topmost [`OverlayId`] that was active when the event arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct BackRequest {
    /// Monotonic input sequence number for this physical/logical Back press.
    pub input_seq: u32,
    /// The topmost overlay layer at the moment the event was dispatched.
    pub target: OverlayId,
}

/// Fixed-capacity, zero-heap overlay stack with single-layer Back consumption.
#[derive(Debug, Clone)]
pub struct OverlayStack<const N: usize = MAX_OVERLAYS> {
    layers: [Option<OverlayId>; N],
    len: usize,
    next_id: u32,
    last_consumed_seq: Option<u32>,
}

impl<const N: usize> Default for OverlayStack<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> OverlayStack<N> {
    /// Creates an empty overlay stack.
    pub const fn new() -> Self {
        Self {
            layers: [None; N],
            len: 0,
            next_id: 1,
            last_consumed_seq: None,
        }
    }

    /// Number of currently active overlay layers.
    #[inline]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when no overlay layers are active.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns the topmost active overlay, if any.
    #[inline]
    pub fn top(&self) -> Option<OverlayId> {
        if self.len == 0 {
            None
        } else {
            self.layers[self.len - 1]
        }
    }

    /// Pushes a new overlay layer and returns its unique generation [`OverlayId`].
    /// Returns `None` if the stack is full or the generation counter would wrap to `0`.
    pub fn push(&mut self) -> Option<OverlayId> {
        if self.len >= N || self.next_id == 0 {
            return None;
        }
        let id = OverlayId(self.next_id);
        self.next_id = self.next_id.wrapping_add(1);
        self.layers[self.len] = Some(id);
        self.len += 1;
        Some(id)
    }

    /// Removes the specified overlay layer, preserving the order of all other layers.
    /// Returns `true` if the layer was present and removed.
    pub fn remove(&mut self, id: OverlayId) -> bool {
        let Some(pos) = self.layers[..self.len]
            .iter()
            .position(|slot| *slot == Some(id))
        else {
            return false;
        };
        for idx in pos..self.len - 1 {
            self.layers[idx] = self.layers[idx + 1];
        }
        self.layers[self.len - 1] = None;
        self.len -= 1;
        true
    }

    /// Binds a Back / Escape event with `input_seq` to the current topmost overlay.
    ///
    /// Returns `None` if:
    /// - no overlay is currently open (the root page must not be popped by this path), or
    /// - `input_seq` has already been consumed by an earlier layer.
    pub fn begin_back(&self, input_seq: u32) -> Option<BackRequest> {
        if self.last_consumed_seq == Some(input_seq) {
            return None;
        }
        self.top().map(|target| BackRequest { input_seq, target })
    }

    /// Consumes `request` and removes `id` if and only if:
    /// 1. `request` is `Some(req)` whose `input_seq` has not been consumed yet,
    /// 2. `req.target == id` (same generation captured when the Back event arrived), and
    /// 3. `id` is currently the topmost overlay.
    ///
    /// On match, clears `*request = None`, records `req.input_seq` as consumed, pops `id`,
    /// and returns `true`. Otherwise returns `false` without mutating the stack.
    pub fn try_close_top(&mut self, request: &mut Option<BackRequest>, id: OverlayId) -> bool {
        let Some(req) = *request else {
            return false;
        };
        if self.last_consumed_seq == Some(req.input_seq) {
            *request = None;
            return false;
        }
        if req.target != id || self.top() != Some(id) {
            return false;
        }
        *request = None;
        self.last_consumed_seq = Some(req.input_seq);
        self.remove(id)
    }

    /// Marks `request` as consumed for `id` without immediately removing `id` from the stack.
    ///
    /// Useful when closing is animated: the caller starts the close transition on `true` and
    /// later calls [`Self::remove`] when the animation finishes, while preventing any newly
    /// opened overlay from consuming the same Back event.
    pub fn consume_for_animated_close(
        &mut self,
        request: &mut Option<BackRequest>,
        id: OverlayId,
    ) -> bool {
        let Some(req) = *request else {
            return false;
        };
        if self.last_consumed_seq == Some(req.input_seq) {
            *request = None;
            return false;
        }
        if req.target != id || self.top() != Some(id) {
            return false;
        }
        *request = None;
        self.last_consumed_seq = Some(req.input_seq);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_back_does_not_close_newly_opened_confirm_dialog_without_animation() {
        let mut stack: OverlayStack = OverlayStack::new();
        let settings = stack.push().expect("push settings");

        // First Back press (seq=1) targets settings overlay.
        let mut back = stack.begin_back(1);
        assert_eq!(
            back,
            Some(BackRequest {
                input_seq: 1,
                target: settings
            })
        );

        // Settings closes immediately and synchronously opens a confirmation dialog.
        assert!(stack.try_close_top(&mut back, settings));
        assert!(back.is_none());
        let confirm = stack.push().expect("push confirm");
        assert_ne!(confirm, settings);

        // Re-delivering the same event or checking the new confirm dialog must not close it.
        assert!(!stack.try_close_top(&mut back, confirm));
        assert!(stack.begin_back(1).is_none());
        assert_eq!(stack.top(), Some(confirm));

        // Second independent Back press (seq=2) closes the confirmation dialog.
        let mut back2 = stack.begin_back(2);
        assert_eq!(
            back2,
            Some(BackRequest {
                input_seq: 2,
                target: confirm
            })
        );
        assert!(stack.try_close_top(&mut back2, confirm));
        assert!(stack.is_empty());

        // Root page is never popped by begin_back when no overlay is open.
        assert!(stack.begin_back(3).is_none());
    }

    #[test]
    fn single_back_does_not_close_newly_opened_confirm_dialog_with_animation() {
        let mut stack: OverlayStack = OverlayStack::new();
        let settings = stack.push().expect("push settings");

        // First Back press (seq=10) starts animated close on settings.
        let mut back = stack.begin_back(10);
        assert!(stack.consume_for_animated_close(&mut back, settings));
        assert!(back.is_none());

        // Settings finishes closing and synchronously opens a confirmation dialog.
        assert!(stack.remove(settings));
        let confirm = stack.push().expect("push confirm");

        // Same sequence number (10) must be ignored even though confirm is now top.
        let mut stale = Some(BackRequest {
            input_seq: 10,
            target: confirm,
        });
        assert!(!stack.try_close_top(&mut stale, confirm));
        assert!(stack.begin_back(10).is_none());
        assert_eq!(stack.top(), Some(confirm));

        // Next distinct Back press (seq=11) closes confirm.
        let mut back2 = stack.begin_back(11);
        assert!(stack.consume_for_animated_close(&mut back2, confirm));
        assert!(stack.remove(confirm));
        assert!(stack.is_empty());
        assert!(stack.begin_back(12).is_none());
    }

    #[test]
    fn back_request_targeting_lower_layer_is_rejected() {
        let mut stack: OverlayStack = OverlayStack::new();
        let first = stack.push().expect("push first");
        let second = stack.push().expect("push second");

        let mut stale_for_first = Some(BackRequest {
            input_seq: 1,
            target: first,
        });
        assert!(!stack.try_close_top(&mut stale_for_first, first));
        assert_eq!(stack.top(), Some(second));
        assert_eq!(stack.len(), 2);
    }

    #[test]
    fn empty_stack_returns_none_without_popping_root() {
        let stack: OverlayStack = OverlayStack::new();
        assert!(stack.is_empty());
        assert!(stack.begin_back(1).is_none());
    }
}
