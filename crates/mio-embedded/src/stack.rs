//! Fixed-capacity, `#![no_std]`, zero-heap stack container unifying paint order and hit order.
//!
//! Covers LY-03:
//! - Sibling layer ordering via `(z_order, insertion_order)`.
//! - Decorative layer pass-through ([`LayerRole::Decorative`]).
//! - Parent viewport clipping for both paint traversal and initial pointer press hit testing.
//! - Simultaneous visual and hit-order updates when layers are swapped or reordered.

use crate::IRect;

/// Role of a layer inside a [`StackLayout`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum LayerRole {
    /// Interactive layer: painted in order and captures initial pointer press hits.
    #[default]
    Interactive,
    /// Decorative layer: painted in order, but allows pointer press hits to pass through.
    Decorative,
}

/// A single sibling entry in a [`StackLayout`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct StackItem {
    /// Caller-assigned stable identifier.
    pub id: u16,
    /// Bounds in physical pixels before parent viewport clipping.
    pub rect: IRect,
    /// Stacking order: higher values paint later (on top) and are hit-tested first.
    pub z_order: i16,
    /// Whether this layer captures pointer presses or passes them through.
    pub role: LayerRole,
}

impl StackItem {
    /// Creates a new interactive stack item.
    #[inline]
    pub const fn interactive(id: u16, rect: IRect, z_order: i16) -> Self {
        Self {
            id,
            rect,
            z_order,
            role: LayerRole::Interactive,
        }
    }

    /// Creates a new decorative (pass-through) stack item.
    #[inline]
    pub const fn decorative(id: u16, rect: IRect, z_order: i16) -> Self {
        Self {
            id,
            rect,
            z_order,
            role: LayerRole::Decorative,
        }
    }
}

/// Fixed-capacity stack container that derives both bottom-to-top paint order
/// and top-to-bottom initial-press hit order from the same sibling ordering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StackLayout<const N: usize> {
    viewport: IRect,
    items: [StackItem; N],
    len: usize,
}

impl<const N: usize> StackLayout<N> {
    /// Creates an empty stack container clipped to `viewport`.
    #[inline]
    pub const fn new(viewport: IRect) -> Self {
        Self {
            viewport,
            items: [StackItem {
                id: 0,
                rect: IRect::EMPTY,
                z_order: 0,
                role: LayerRole::Interactive,
            }; N],
            len: 0,
        }
    }

    /// Returns the parent viewport clip rectangle.
    #[inline]
    pub const fn viewport(&self) -> IRect {
        self.viewport
    }

    /// Updates the parent viewport clip rectangle.
    #[inline]
    pub fn set_viewport(&mut self, viewport: IRect) {
        self.viewport = viewport;
    }

    /// Number of items currently stored.
    #[inline]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when the stack contains no items.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Appends an item to the stack. Returns `false` if capacity `N` is reached.
    #[inline]
    pub fn push(&mut self, item: StackItem) -> bool {
        if self.len >= N {
            return false;
        }
        self.items[self.len] = item;
        self.len += 1;
        true
    }

    /// Looks up an item by its `id`.
    #[inline]
    pub fn get(&self, id: u16) -> Option<&StackItem> {
        self.items[..self.len].iter().find(|it| it.id == id)
    }

    /// Updates an item's `z_order`. Returns `false` if `id` is not found.
    #[inline]
    pub fn set_z_order(&mut self, id: u16, z_order: i16) -> bool {
        if let Some(item) = self.items[..self.len].iter_mut().find(|it| it.id == id) {
            item.z_order = z_order;
            true
        } else {
            false
        }
    }

    /// Swaps the stacking order of two items identified by `a_id` and `b_id`.
    ///
    /// Swaps both their `z_order` values and their tie-breaking array positions
    /// so visual order and hit order always update simultaneously, even when both
    /// items share the same `z_order`.
    pub fn swap_order(&mut self, a_id: u16, b_id: u16) -> bool {
        let Some(a_idx) = self.index_of(a_id) else {
            return false;
        };
        let Some(b_idx) = self.index_of(b_id) else {
            return false;
        };
        if a_idx == b_idx {
            return true;
        }
        let a_z = self.items[a_idx].z_order;
        let b_z = self.items[b_idx].z_order;
        self.items.swap(a_idx, b_idx);
        self.items[a_idx].z_order = a_z;
        self.items[b_idx].z_order = b_z;
        true
    }

    /// Clips `item.rect` against the parent viewport, returning `None` if empty.
    #[inline]
    pub const fn clipped_rect(&self, item: &StackItem) -> Option<IRect> {
        let r = item.rect.intersect(self.viewport);
        if r.is_empty() { None } else { Some(r) }
    }

    /// Iterates visible items in bottom-to-top paint order, each paired with its
    /// viewport-clipped rectangle.
    ///
    /// Uses an in-place insertion sort over a fixed-size index array (zero heap).
    pub fn for_each_draw<F: FnMut(&StackItem, IRect)>(&self, mut f: F) {
        let order = self.sorted_indices();
        for &idx in &order[..self.len] {
            let item = &self.items[idx];
            if let Some(clipped) = self.clipped_rect(item) {
                f(item, clipped);
            }
        }
    }

    /// Performs initial pointer press hit testing in exact reverse of [`Self::for_each_draw`]
    /// (top-to-bottom).
    ///
    /// - Points outside [`Self::viewport`] never hit.
    /// - [`LayerRole::Decorative`] layers are skipped (pass-through).
    /// - Only the topmost [`LayerRole::Interactive`] layer whose clipped rect contains
    ///   `(px, py)` receives the press.
    pub fn hit_test(&self, px: i32, py: i32) -> Option<u16> {
        if !self.viewport.contains(px, py) {
            return None;
        }
        let order = self.sorted_indices();
        for &idx in order[..self.len].iter().rev() {
            let item = &self.items[idx];
            if item.role == LayerRole::Decorative {
                continue;
            }
            if let Some(clipped) = self.clipped_rect(item)
                && clipped.contains(px, py)
            {
                return Some(item.id);
            }
        }
        None
    }

    #[inline]
    fn index_of(&self, id: u16) -> Option<usize> {
        self.items[..self.len].iter().position(|it| it.id == id)
    }

    /// Returns item indices sorted ascending by `(z_order, insertion_index)`.
    fn sorted_indices(&self) -> [usize; N] {
        let mut order = [0usize; N];
        for (i, slot) in order[..self.len].iter_mut().enumerate() {
            *slot = i;
        }
        for i in 1..self.len {
            let key = order[i];
            let key_z = self.items[key].z_order;
            let mut j = i;
            while j > 0 {
                let prev = order[j - 1];
                let prev_z = self.items[prev].z_order;
                if prev_z > key_z {
                    order[j] = prev;
                    j -= 1;
                } else {
                    break;
                }
            }
            order[j] = key;
        }
        order
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_buttons_only_topmost_receives_press() {
        let viewport = IRect::new(0, 0, 120, 80);
        let mut stack = StackLayout::<4>::new(viewport);
        assert!(stack.push(StackItem::interactive(1, IRect::new(10, 10, 50, 30), 0)));
        assert!(stack.push(StackItem::interactive(2, IRect::new(30, 20, 50, 30), 1)));

        let mut draw_ids = [0u16; 4];
        let mut draw_len = 0;
        stack.for_each_draw(|item, _| {
            draw_ids[draw_len] = item.id;
            draw_len += 1;
        });
        assert_eq!(&draw_ids[..draw_len], &[1, 2]);

        // Inside overlap: only top button (id 2) hits.
        assert_eq!(stack.hit_test(35, 25), Some(2));
        // Only bottom button (id 1).
        assert_eq!(stack.hit_test(15, 15), Some(1));
        // Only top button (id 2).
        assert_eq!(stack.hit_test(70, 40), Some(2));
        // Empty space.
        assert_eq!(stack.hit_test(100, 70), None);
    }

    #[test]
    fn decorative_layer_allows_hit_passthrough() {
        let viewport = IRect::new(0, 0, 120, 80);
        let mut stack = StackLayout::<4>::new(viewport);
        assert!(stack.push(StackItem::interactive(1, IRect::new(10, 10, 60, 40), 0)));
        assert!(stack.push(StackItem::decorative(99, IRect::new(0, 0, 120, 80), 10)));

        let mut draw_ids = [0u16; 4];
        let mut draw_len = 0;
        stack.for_each_draw(|item, _| {
            draw_ids[draw_len] = item.id;
            draw_len += 1;
        });
        // Decorative layer still paints on top.
        assert_eq!(&draw_ids[..draw_len], &[1, 99]);
        // Hit passes through decorative layer to interactive button beneath.
        assert_eq!(stack.hit_test(20, 20), Some(1));
        // Decorative layer alone does not hit.
        assert_eq!(stack.hit_test(100, 70), None);
    }

    #[test]
    fn parent_viewport_clips_draw_and_blocks_outside_hits() {
        let viewport = IRect::new(10, 10, 40, 30);
        let mut stack = StackLayout::<4>::new(viewport);
        assert!(stack.push(StackItem::interactive(1, IRect::new(0, 0, 100, 100), 0)));
        // Completely outside viewport: skipped on draw and hit.
        assert!(stack.push(StackItem::interactive(2, IRect::new(60, 60, 20, 20), 5)));

        let mut drawn: [(u16, IRect); 4] = [(0, IRect::EMPTY); 4];
        let mut n = 0;
        stack.for_each_draw(|item, clipped| {
            drawn[n] = (item.id, clipped);
            n += 1;
        });
        assert_eq!(n, 1);
        assert_eq!(drawn[0], (1, viewport));

        assert_eq!(stack.hit_test(20, 20), Some(1));
        assert_eq!(stack.hit_test(5, 5), None);
        assert_eq!(stack.hit_test(65, 65), None);
    }

    #[test]
    fn swap_order_updates_visual_and_hit_order_simultaneously() {
        let viewport = IRect::new(0, 0, 100, 100);
        let mut stack = StackLayout::<4>::new(viewport);
        // Same z_order: insertion order makes id 2 draw on top of id 1.
        assert!(stack.push(StackItem::interactive(1, IRect::new(10, 10, 50, 50), 0)));
        assert!(stack.push(StackItem::interactive(2, IRect::new(20, 20, 50, 50), 0)));

        assert_eq!(stack.hit_test(30, 30), Some(2));
        assert!(stack.swap_order(1, 2));

        let mut draw_ids = [0u16; 4];
        let mut draw_len = 0;
        stack.for_each_draw(|item, _| {
            draw_ids[draw_len] = item.id;
            draw_len += 1;
        });
        assert_eq!(&draw_ids[..draw_len], &[2, 1]);
        assert_eq!(stack.hit_test(30, 30), Some(1));
    }

    #[test]
    fn push_respects_fixed_capacity() {
        let mut stack = StackLayout::<1>::new(IRect::new(0, 0, 10, 10));
        assert!(stack.push(StackItem::interactive(1, IRect::new(0, 0, 10, 10), 0)));
        assert!(!stack.push(StackItem::interactive(2, IRect::new(0, 0, 10, 10), 1)));
        assert_eq!(stack.len(), 1);
        assert!(!stack.is_empty());
    }
}
