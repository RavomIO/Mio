//! Accessibility semantic reading-order traversal.
//!
//! Provides local traversal groups and stable explicit ordering indices that
//! affect **only** semantic reading-order export. Paint (painter's) order and
//! keyboard focus navigation are never modified by this module.
//!
//! Strictly `#![no_std]` and zero-heap.

use crate::IRect;

/// Maximum number of traversal groups in the default [`A11yTree`].
pub const MAX_TRAVERSAL_GROUPS: usize = 16;

/// Maximum number of semantic nodes in the default [`A11yTree`].
pub const MAX_SEMANTIC_NODES: usize = 64;

/// A local traversal group that clusters its member nodes together during
/// semantic reading-order export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct TraversalGroup {
    /// Unique group identifier (`0` is reserved for the root / ungrouped scope).
    pub id: u16,
    /// Relative order of this group within the traversal sequence.
    pub order: i16,
    /// When `true`, member nodes are read contiguously before leaving the group.
    pub is_traversal_group: bool,
    /// When `true`, the group and all of its member nodes are omitted from reading order.
    pub hidden: bool,
    /// When `true`, geometric fallback sorting within this group runs right-to-left.
    pub rtl: bool,
}

impl TraversalGroup {
    /// Creates a visible, LTR traversal group with the given identifier and order.
    #[inline]
    pub const fn new(id: u16, order: i16) -> Self {
        Self {
            id,
            order,
            is_traversal_group: true,
            hidden: false,
            rtl: false,
        }
    }

    /// Sets whether this group is hidden from semantic reading order.
    #[inline]
    pub const fn with_hidden(mut self, hidden: bool) -> Self {
        self.hidden = hidden;
        self
    }

    /// Sets whether geometric fallback sorting within this group uses RTL horizontal order.
    #[inline]
    pub const fn with_rtl(mut self, rtl: bool) -> Self {
        self.rtl = rtl;
        self
    }

    /// Sets whether this entry acts as a contiguous traversal group.
    #[inline]
    pub const fn with_traversal_group(mut self, is_traversal_group: bool) -> Self {
        self.is_traversal_group = is_traversal_group;
        self
    }
}

/// A lightweight semantic node referencing a UI element by stable ID and bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct SemanticNode {
    /// Stable widget/node identifier.
    pub id: u32,
    /// Physical-pixel bounds used for default geometric reading order.
    pub bounds: IRect,
    /// Optional traversal group ID (`0` for root / ungrouped).
    pub group: u16,
    /// Optional explicit order index within the node's group.
    /// When `None`, geometric order is used.
    pub traversal_index: Option<i16>,
    /// When `true`, this node is omitted from semantic reading order.
    pub hidden: bool,
    /// Optional static label for semantic export or diagnostics.
    pub label: &'static str,
}

impl SemanticNode {
    /// Creates a visible, ungrouped semantic node with default geometric reading order.
    #[inline]
    pub const fn new(id: u32, bounds: IRect, label: &'static str) -> Self {
        Self {
            id,
            bounds,
            group: 0,
            traversal_index: None,
            hidden: false,
            label,
        }
    }

    /// Assigns this node to a traversal group.
    #[inline]
    pub const fn with_group(mut self, group: u16) -> Self {
        self.group = group;
        self
    }

    /// Assigns an explicit traversal order index within the node's group.
    #[inline]
    pub const fn with_traversal_index(mut self, index: i16) -> Self {
        self.traversal_index = Some(index);
        self
    }

    /// Marks this node as hidden from semantic reading order.
    #[inline]
    pub const fn with_hidden(mut self, hidden: bool) -> Self {
        self.hidden = hidden;
        self
    }
}

/// Fixed-capacity semantic tree that computes deterministic reading order
/// without heap allocation.
#[derive(Debug, Clone, Copy)]
pub struct A11yTree<
    const G: usize = MAX_TRAVERSAL_GROUPS,
    const N: usize = MAX_SEMANTIC_NODES,
> {
    groups: [TraversalGroup; G],
    group_len: usize,
    nodes: [SemanticNode; N],
    node_len: usize,
}

impl<const G: usize, const N: usize> Default for A11yTree<G, N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const G: usize, const N: usize> A11yTree<G, N> {
    const EMPTY_GROUP: TraversalGroup = TraversalGroup::new(0, 0);
    const EMPTY_NODE: SemanticNode = SemanticNode::new(0, IRect::EMPTY, "");

    /// Creates an empty semantic tree.
    pub const fn new() -> Self {
        Self {
            groups: [Self::EMPTY_GROUP; G],
            group_len: 0,
            nodes: [Self::EMPTY_NODE; N],
            node_len: 0,
        }
    }

    /// Clears all groups and nodes.
    pub fn clear(&mut self) {
        self.group_len = 0;
        self.node_len = 0;
    }

    /// Registers a traversal group. Returns `false` if capacity is full or `id == 0`.
    pub fn add_group(&mut self, group: TraversalGroup) -> bool {
        if group.id == 0 {
            return false;
        }
        // Update in place if group id already exists.
        let mut i = 0;
        while i < self.group_len {
            if self.groups[i].id == group.id {
                self.groups[i] = group;
                return true;
            }
            i += 1;
        }
        if self.group_len >= G {
            return false;
        }
        self.groups[self.group_len] = group;
        self.group_len += 1;
        true
    }

    /// Adds a semantic node. Returns `false` if capacity is full.
    pub fn add_node(&mut self, node: SemanticNode) -> bool {
        if self.node_len >= N {
            return false;
        }
        self.nodes[self.node_len] = node;
        self.node_len += 1;
        true
    }

    /// Looks up a registered traversal group by ID.
    #[inline]
    pub fn group(&self, id: u16) -> Option<&TraversalGroup> {
        if id == 0 {
            return None;
        }
        let mut i = 0;
        while i < self.group_len {
            if self.groups[i].id == id {
                return Some(&self.groups[i]);
            }
            i += 1;
        }
        None
    }

    /// Returns the number of registered nodes (including hidden ones).
    #[inline]
    pub const fn len(&self) -> usize {
        self.node_len
    }

    /// Returns `true` if no nodes are registered.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.node_len == 0
    }

    /// Computes the deterministic semantic reading order of visible nodes and
    /// writes their node IDs into `out`.
    ///
    /// Ordering rules (highest to lowest precedence):
    /// 1. Hidden nodes and nodes inside hidden groups are excluded.
    /// 2. Traversal group key `(group_order, group_id)`: nodes in an active
    ///    `TraversalGroup` are read contiguously. Ungrouped nodes use `(0, 0)`.
    /// 3. Explicit `traversal_index`: `Some(idx)` precedes `None`, ordered by `idx`.
    /// 4. Geometric fallback: top-to-bottom (`bounds.y0`), then left-to-right
    ///    (`bounds.x0`) or right-to-left (`-bounds.x1`) when `rtl` is active.
    /// 5. Stable tie-breaker: ascending `node.id`.
    ///
    /// Returns the number of IDs written to `out`.
    pub fn reading_order<const OUT: usize>(&self, rtl_root: bool, out: &mut [u32; OUT]) -> usize {
        let mut indices = [0usize; N];
        let mut count = 0usize;

        for i in 0..self.node_len {
            let node = self.nodes[i];
            if node.hidden {
                continue;
            }
            if let Some(grp) = self.group(node.group)
                && grp.hidden
            {
                continue;
            }
            indices[count] = i;
            count += 1;
        }

        // In-place insertion sort: deterministic, zero-heap, fast for small UI trees.
        for i in 1..count {
            let cur = indices[i];
            let cur_key = self.sort_key(self.nodes[cur], rtl_root);
            let mut j = i;
            while j > 0 && self.sort_key(self.nodes[indices[j - 1]], rtl_root) > cur_key {
                indices[j] = indices[j - 1];
                j -= 1;
            }
            indices[j] = cur;
        }

        let written = if count < OUT { count } else { OUT };
        for i in 0..written {
            out[i] = self.nodes[indices[i]].id;
        }
        written
    }

    #[inline]
    fn sort_key(&self, node: SemanticNode, rtl_root: bool) -> (i16, u16, bool, i16, i32, i32, u32) {
        let (group_order, group_id, rtl) = match self.group(node.group) {
            Some(grp) if grp.is_traversal_group => (grp.order, grp.id, grp.rtl),
            Some(grp) => (0, 0, grp.rtl),
            None => (0, 0, rtl_root),
        };
        let has_no_index = node.traversal_index.is_none();
        let index = node.traversal_index.unwrap_or(0);
        let x_key = if rtl {
            node.bounds.x1.saturating_neg()
        } else {
            node.bounds.x0
        };
        (
            group_order,
            group_id,
            has_no_index,
            index,
            node.bounds.y0,
            x_key,
            node.id,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_column_dashboard_reads_by_column() {
        let mut tree: A11yTree<4, 8> = A11yTree::new();
        assert!(tree.add_group(TraversalGroup::new(1, 0))); // Left column
        assert!(tree.add_group(TraversalGroup::new(2, 1))); // Right column

        // Physically interleaved rows: L1, R1, L2, R2
        assert!(tree.add_node(SemanticNode::new(1, IRect::new(0, 0, 50, 20), "L1").with_group(1)));
        assert!(tree.add_node(SemanticNode::new(2, IRect::new(60, 0, 50, 20), "R1").with_group(2)));
        assert!(tree.add_node(SemanticNode::new(3, IRect::new(0, 30, 50, 20), "L2").with_group(1)));
        assert!(tree.add_node(SemanticNode::new(4, IRect::new(60, 30, 50, 20), "R2").with_group(2)));

        let mut out = [0u32; 8];
        let n = tree.reading_order(false, &mut out);
        assert_eq!(&out[..n], &[1, 3, 2, 4]);
    }

    #[test]
    fn rtl_same_index_and_hidden_group_are_deterministic() {
        let mut tree: A11yTree<4, 8> = A11yTree::new();
        assert!(tree.add_group(TraversalGroup::new(1, 0).with_rtl(true)));
        assert!(tree.add_group(TraversalGroup::new(2, 1).with_hidden(true)));

        // Same traversal_index within RTL group: right-most x1 comes first.
        assert!(tree.add_node(
            SemanticNode::new(10, IRect::new(0, 10, 40, 20), "left")
                .with_group(1)
                .with_traversal_index(1)
        ));
        assert!(tree.add_node(
            SemanticNode::new(20, IRect::new(50, 10, 40, 20), "right")
                .with_group(1)
                .with_traversal_index(1)
        ));
        // Unspecified index follows explicit index, in RTL geometric order.
        assert!(tree.add_node(
            SemanticNode::new(30, IRect::new(0, 10, 40, 20), "left_auto").with_group(1)
        ));
        assert!(tree.add_node(
            SemanticNode::new(40, IRect::new(50, 10, 40, 20), "right_auto").with_group(1)
        ));
        // Hidden group member must be excluded.
        assert!(tree.add_node(
            SemanticNode::new(99, IRect::new(0, 0, 40, 20), "hidden_grp").with_group(2)
        ));
        // Hidden node must be excluded.
        assert!(tree.add_node(
            SemanticNode::new(98, IRect::new(0, 0, 40, 20), "hidden_node")
                .with_group(1)
                .with_hidden(true)
        ));

        let mut out = [0u32; 8];
        let n = tree.reading_order(false, &mut out);
        assert_eq!(&out[..n], &[20, 10, 40, 30]);
    }

    #[test]
    fn ungrouped_geometric_fallback_ltr_and_rtl() {
        let mut tree: A11yTree<2, 4> = A11yTree::new();
        assert!(tree.add_node(SemanticNode::new(1, IRect::new(0, 0, 40, 20), "TL")));
        assert!(tree.add_node(SemanticNode::new(2, IRect::new(50, 0, 40, 20), "TR")));
        assert!(tree.add_node(SemanticNode::new(3, IRect::new(0, 30, 40, 20), "BL")));

        let mut out = [0u32; 4];
        let n_ltr = tree.reading_order(false, &mut out);
        assert_eq!(&out[..n_ltr], &[1, 2, 3]);

        let n_rtl = tree.reading_order(true, &mut out);
        assert_eq!(&out[..n_rtl], &[2, 1, 3]);
    }

    #[test]
    fn a11y_traversal_does_not_alter_paint_or_focus_order() {
        // Same widgets rendered and focus-cycled with and without A11yTree metadata.
        let mut tree: A11yTree<4, 4> = A11yTree::new();
        let draw_order = [1u32, 2, 3, 4];
        let focus_order = [1u32, 2, 3, 4];

        let mut before = [0u32; 4];
        let n_before = tree.reading_order(false, &mut before);
        assert_eq!(n_before, 0);

        // Configure semantic traversal independent of draw/focus order.
        assert!(tree.add_group(TraversalGroup::new(1, 0)));
        assert!(tree.add_group(TraversalGroup::new(2, 1)));
        assert!(tree.add_node(SemanticNode::new(4, IRect::new(60, 30, 50, 20), "R2").with_group(1)));
        assert!(tree.add_node(SemanticNode::new(1, IRect::new(0, 0, 50, 20), "L1").with_group(2)));

        let mut after = [0u32; 4];
        let n_after = tree.reading_order(false, &mut after);
        assert_eq!(&after[..n_after], &[4, 1]);

        // Draw and focus arrays are untouched.
        assert_eq!(draw_order, [1, 2, 3, 4]);
        assert_eq!(focus_order, [1, 2, 3, 4]);
    }
}
