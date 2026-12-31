//! Compose-style semantic merging, clearing, and decorative hiding.
//!
//! Provides a `#![no_std]`, zero-heap semantic tree where the raw node tree
//! and the merged accessibility tree can be inspected independently.
//!
//! - [`MergePolicy::MergeDescendants`] merges passive descendant labels and
//!   values into a composite control while keeping descendants that carry
//!   independent actions (for example, a delete button inside a card).
//! - [`MergePolicy::ClearAndSet`] replaces the subtree's semantics with the
//!   node's own label, value, and actions.
//! - [`MergePolicy::Hide`] marks a node (and its subtree) as decorative and
//!   clears its actions in the merged output.

use crate::text::FixedText;

/// Bitmask of executable accessibility actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct SemanticActions(u8);

impl SemanticActions {
    pub const NONE: Self = Self(0);
    pub const PRESS: Self = Self(1 << 0);
    pub const FOCUS: Self = Self(1 << 1);
    pub const INCREMENT: Self = Self(1 << 2);
    pub const DECREMENT: Self = Self(1 << 3);
    pub const TOGGLE: Self = Self(1 << 4);
    pub const SCROLL: Self = Self(1 << 5);

    #[inline]
    pub const fn bits(self) -> u8 {
        self.0
    }

    #[inline]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    #[inline]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    #[inline]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[inline]
    pub const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }
}

/// How a node combines or replaces descendant semantics in the merged tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum MergePolicy {
    /// Keep this node and its children separate.
    #[default]
    None,
    /// Merge passive descendant labels/values into this node while preserving
    /// descendants that expose independent actions.
    MergeDescendants,
    /// Replace the entire subtree with this node's own semantics.
    ClearAndSet,
    /// Hide this node and its subtree as decorative, clearing actions.
    Hide,
}

/// Single node in a raw or merged semantic tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SemanticNode<const CAP: usize = 32> {
    pub id: u16,
    pub parent: Option<u16>,
    pub label: FixedText<CAP>,
    pub value: FixedText<CAP>,
    pub actions: SemanticActions,
    pub policy: MergePolicy,
    pub hidden: bool,
}

impl<const CAP: usize> SemanticNode<CAP> {
    pub fn new(id: u16, parent: Option<u16>, label: &str) -> Self {
        let mut lbl = FixedText::new();
        let _ = lbl.push_str(label);
        Self {
            id,
            parent,
            label: lbl,
            value: FixedText::new(),
            actions: SemanticActions::NONE,
            policy: MergePolicy::None,
            hidden: false,
        }
    }

    #[inline]
    pub fn with_value(mut self, value: &str) -> Self {
        let mut val = FixedText::new();
        let _ = val.push_str(value);
        self.value = val;
        self
    }

    #[inline]
    pub const fn with_actions(mut self, actions: SemanticActions) -> Self {
        self.actions = actions;
        self
    }

    #[inline]
    pub const fn with_policy(mut self, policy: MergePolicy) -> Self {
        self.policy = policy;
        if matches!(policy, MergePolicy::Hide) {
            self.hidden = true;
        }
        self
    }

    #[inline]
    pub const fn with_hidden(mut self, hidden: bool) -> Self {
        self.hidden = hidden;
        self
    }

    #[inline]
    pub const fn is_hidden(&self) -> bool {
        self.hidden || matches!(self.policy, MergePolicy::Hide)
    }

    #[inline]
    pub const fn has_independent_action(&self) -> bool {
        !self.actions.is_empty()
    }
}

/// Fixed-capacity semantic tree supporting independent raw and merged views.
#[derive(Debug, Clone, Copy)]
pub struct SemanticTree<const N: usize = 32, const CAP: usize = 32> {
    nodes: [Option<SemanticNode<CAP>>; N],
    len: usize,
}

impl<const N: usize, const CAP: usize> Default for SemanticTree<N, CAP> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize, const CAP: usize> SemanticTree<N, CAP> {
    pub const fn new() -> Self {
        Self {
            nodes: [const { None }; N],
            len: 0,
        }
    }

    #[inline]
    pub const fn len(&self) -> usize {
        self.len
    }

    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Appends a node to the tree. Returns `false` when capacity is reached.
    pub fn push(&mut self, node: SemanticNode<CAP>) -> bool {
        if self.len >= N {
            return false;
        }
        self.nodes[self.len] = Some(node);
        self.len += 1;
        true
    }

    /// Returns the raw node slice (up to `len()`).
    pub fn get(&self, index: usize) -> Option<&SemanticNode<CAP>> {
        self.nodes.get(index).and_then(Option::as_ref)
    }

    /// Looks up a node by its semantic ID.
    pub fn find_by_id(&self, id: u16) -> Option<&SemanticNode<CAP>> {
        let mut i = 0;
        while i < self.len {
            if let Some(node) = &self.nodes[i]
                && node.id == id
            {
                return Some(node);
            }
            i += 1;
        }
        None
    }

    /// Returns `true` if `node_id` is inside a hidden ancestor or hidden itself.
    fn is_effectively_hidden(&self, node: &SemanticNode<CAP>) -> bool {
        if node.is_hidden() {
            return true;
        }
        let mut cur_parent = node.parent;
        let mut depth = 0usize;
        while let Some(pid) = cur_parent {
            if depth >= N {
                break;
            }
            let Some(p) = self.find_by_id(pid) else {
                break;
            };
            if p.is_hidden() {
                return true;
            }
            cur_parent = p.parent;
            depth += 1;
        }
        false
    }

    /// Returns `true` if `node` has an ancestor with `ClearAndSet`.
    fn is_cleared_by_ancestor(&self, node: &SemanticNode<CAP>) -> bool {
        let mut cur_parent = node.parent;
        let mut depth = 0usize;
        while let Some(pid) = cur_parent {
            if depth >= N {
                break;
            }
            let Some(p) = self.find_by_id(pid) else {
                break;
            };
            if matches!(p.policy, MergePolicy::ClearAndSet) {
                return true;
            }
            cur_parent = p.parent;
            depth += 1;
        }
        false
    }

    /// Finds the nearest non-hidden ancestor that has `MergeDescendants`.
    fn nearest_merge_ancestor(&self, node: &SemanticNode<CAP>) -> Option<u16> {
        let mut cur_parent = node.parent;
        let mut depth = 0usize;
        while let Some(pid) = cur_parent {
            if depth >= N {
                break;
            }
            let p = self.find_by_id(pid)?;
            if p.is_hidden() {
                return None;
            }
            if matches!(p.policy, MergePolicy::ClearAndSet) {
                return None;
            }
            if matches!(p.policy, MergePolicy::MergeDescendants) {
                return Some(p.id);
            }
            cur_parent = p.parent;
            depth += 1;
        }
        None
    }

    /// Builds the merged accessibility tree without mutating the raw tree.
    ///
    /// - Hidden nodes and their descendants are omitted and have their actions cleared.
    /// - `ClearAndSet` keeps only the node's own label, value, and actions.
    /// - `MergeDescendants` folds passive descendant labels/values into the ancestor
    ///   while preserving descendants that have independent actions.
    pub fn merge(&self) -> SemanticTree<N, CAP> {
        let mut out = SemanticTree::<N, CAP>::new();

        // First pass: emit all visible nodes that are not cleared by an ancestor
        // and not passive descendants of a `MergeDescendants` ancestor.
        let mut i = 0;
        while i < self.len {
            let Some(node) = &self.nodes[i] else {
                i += 1;
                continue;
            };
            if self.is_effectively_hidden(node) || self.is_cleared_by_ancestor(node) {
                i += 1;
                continue;
            }

            if let Some(merge_pid) = self.nearest_merge_ancestor(node) {
                if node.has_independent_action() {
                    // Preserve actionable child separately so it remains reachable.
                    let mut preserved = *node;
                    preserved.parent = Some(merge_pid);
                    out.push(preserved);
                }
                i += 1;
                continue;
            }

            let mut emitted = *node;
            if matches!(emitted.policy, MergePolicy::ClearAndSet) {
                emitted.policy = MergePolicy::ClearAndSet;
            }
            out.push(emitted);
            i += 1;
        }

        // Second pass: fold passive descendant labels/values into their nearest
        // `MergeDescendants` ancestor in `out`.
        let mut j = 0;
        while j < self.len {
            let Some(node) = &self.nodes[j] else {
                j += 1;
                continue;
            };
            if self.is_effectively_hidden(node) || self.is_cleared_by_ancestor(node) {
                j += 1;
                continue;
            }
            if node.has_independent_action() {
                j += 1;
                continue;
            }
            let Some(merge_pid) = self.nearest_merge_ancestor(node) else {
                j += 1;
                continue;
            };

            let mut k = 0;
            while k < out.len {
                if let Some(target) = out.nodes[k].as_mut()
                    && target.id == merge_pid
                {
                    append_non_empty(&mut target.label, node.label.as_str());
                    append_non_empty(&mut target.value, node.value.as_str());
                    break;
                }
                k += 1;
            }
            j += 1;
        }

        out
    }
}

fn append_non_empty<const CAP: usize>(dst: &mut FixedText<CAP>, part: &str) {
    let trimmed = part.trim();
    if trimmed.is_empty() {
        return;
    }
    if dst.as_str() == trimmed {
        return;
    }
    if !dst.is_empty() {
        let _ = dst.push_str(", ");
    }
    let _ = dst.push_str(trimmed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_with_icon_and_label_merges_once() {
        let mut raw = SemanticTree::<8, 48>::new();
        raw.push(
            SemanticNode::new(1, None, "")
                .with_actions(SemanticActions::TOGGLE)
                .with_policy(MergePolicy::MergeDescendants),
        );
        raw.push(
            SemanticNode::new(2, Some(1), "icon-wifi")
                .with_policy(MergePolicy::Hide),
        );
        raw.push(SemanticNode::new(3, Some(1), "Wi-Fi").with_value("On"));

        let merged = raw.merge();
        assert_eq!(raw.len(), 3);
        assert_eq!(merged.len(), 1);
        let root = merged.find_by_id(1).unwrap();
        assert_eq!(root.label.as_str(), "Wi-Fi");
        assert_eq!(root.value.as_str(), "On");
        assert!(root.actions.contains(SemanticActions::TOGGLE));
        assert!(merged.find_by_id(2).is_none());
    }

    #[test]
    fn card_preserves_independent_delete_button() {
        let mut raw = SemanticTree::<8, 48>::new();
        raw.push(
            SemanticNode::new(10, None, "Battery")
                .with_value("85%")
                .with_policy(MergePolicy::MergeDescendants),
        );
        raw.push(SemanticNode::new(11, Some(10), "Charging"));
        raw.push(
            SemanticNode::new(12, Some(10), "Delete")
                .with_actions(SemanticActions::PRESS),
        );

        let merged = raw.merge();
        assert_eq!(merged.len(), 2);
        let card = merged.find_by_id(10).unwrap();
        assert_eq!(card.label.as_str(), "Battery, Charging");
        assert_eq!(card.value.as_str(), "85%");

        let delete_btn = merged.find_by_id(12).unwrap();
        assert_eq!(delete_btn.label.as_str(), "Delete");
        assert!(delete_btn.actions.contains(SemanticActions::PRESS));
    }

    #[test]
    fn nested_merge_and_empty_labels_do_not_add_separators() {
        let mut raw = SemanticTree::<8, 48>::new();
        raw.push(
            SemanticNode::new(1, None, "")
                .with_policy(MergePolicy::MergeDescendants),
        );
        raw.push(SemanticNode::new(2, Some(1), "   "));
        raw.push(SemanticNode::new(3, Some(1), "Header"));
        raw.push(SemanticNode::new(4, Some(3), "Detail"));

        let merged = raw.merge();
        assert_eq!(merged.len(), 1);
        assert_eq!(merged.find_by_id(1).unwrap().label.as_str(), "Header, Detail");
    }

    #[test]
    fn clear_and_set_replaces_subtree_and_hides_actions() {
        let mut raw = SemanticTree::<8, 48>::new();
        raw.push(
            SemanticNode::new(1, None, "Custom Switch")
                .with_value("Off")
                .with_actions(SemanticActions::TOGGLE)
                .with_policy(MergePolicy::ClearAndSet),
        );
        raw.push(
            SemanticNode::new(2, Some(1), "Inner Button")
                .with_actions(SemanticActions::PRESS),
        );

        let merged = raw.merge();
        assert_eq!(raw.len(), 2);
        assert_eq!(merged.len(), 1);
        let root = merged.find_by_id(1).unwrap();
        assert_eq!(root.label.as_str(), "Custom Switch");
        assert_eq!(root.value.as_str(), "Off");
        assert!(merged.find_by_id(2).is_none());
    }

    #[test]
    fn hidden_subtree_clears_actions_in_merged_tree() {
        let mut raw = SemanticTree::<8, 48>::new();
        raw.push(
            SemanticNode::new(1, None, "Banner")
                .with_actions(SemanticActions::PRESS)
                .with_policy(MergePolicy::Hide),
        );
        raw.push(
            SemanticNode::new(2, Some(1), "Close")
                .with_actions(SemanticActions::PRESS),
        );

        let merged = raw.merge();
        assert_eq!(raw.len(), 2);
        assert!(raw.find_by_id(1).unwrap().actions.contains(SemanticActions::PRESS));
        assert!(merged.is_empty());
    }
}
