//! Pixel-independent, fixed-capacity accessibility semantic snapshot.
//!
//! Provides a `#![no_std]`, zero-heap semantic tree for screen-reader bridges
//! and automated UI checks. Recording the same control ID across multiple
//! strip-rendering passes deduplicates in place, so a multi-strip frame emits
//! a single semantic entry per control.

use crate::IRect;
use crate::text::FixedText;

/// Semantic role of an accessible UI control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum A11yRole {
    #[default]
    Unknown,
    Text,
    Button,
    Checkbox,
    Toggle,
    Slider,
    ProgressBar,
    Group,
    Dialog,
    List,
    ListItem,
    Tab,
    Image,
    Input,
}

/// Bitmask of actions currently executable on a control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct A11yActions(u8);

impl A11yActions {
    pub const NONE: Self = Self(0);
    pub const PRESS: Self = Self(1 << 0);
    pub const FOCUS: Self = Self(1 << 1);
    pub const INCREMENT: Self = Self(1 << 2);
    pub const DECREMENT: Self = Self(1 << 3);
    pub const TOGGLE: Self = Self(1 << 4);
    pub const SCROLL: Self = Self(1 << 5);

    /// Raw bitmask representation.
    #[inline]
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Returns `true` when no actions are available.
    #[inline]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Returns `true` if all bits in `other` are present in `self`.
    #[inline]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Combines two action bitmasks.
    #[inline]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Removes bits in `other` from `self`.
    #[inline]
    pub const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }
}

/// Bitmask of semantic states for a control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct A11yState(u8);

impl A11yState {
    pub const NONE: Self = Self(0);
    pub const HIDDEN: Self = Self(1 << 0);
    pub const DISABLED: Self = Self(1 << 1);
    pub const FOCUSED: Self = Self(1 << 2);
    pub const CHECKED: Self = Self(1 << 3);
    pub const SELECTED: Self = Self(1 << 4);
    pub const EXPANDED: Self = Self(1 << 5);

    /// Raw bitmask representation.
    #[inline]
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Returns `true` if all bits in `other` are present in `self`.
    #[inline]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Combines two state bitmasks.
    #[inline]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Returns `true` when the control is hidden and must not be exposed.
    #[inline]
    pub const fn is_hidden(self) -> bool {
        self.contains(Self::HIDDEN)
    }

    /// Returns `true` when the control is disabled.
    #[inline]
    pub const fn is_disabled(self) -> bool {
        self.contains(Self::DISABLED)
    }

    /// Returns `true` when the control currently holds focus.
    #[inline]
    pub const fn is_focused(self) -> bool {
        self.contains(Self::FOCUSED)
    }

    /// Returns `true` when the control is checked.
    #[inline]
    pub const fn is_checked(self) -> bool {
        self.contains(Self::CHECKED)
    }
}

/// A single accessible control snapshot stored inline on the stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct A11yNode<const NAME_CAP: usize = 32, const VALUE_CAP: usize = 32> {
    pub id: u32,
    pub role: A11yRole,
    pub name: FixedText<NAME_CAP>,
    pub value: FixedText<VALUE_CAP>,
    pub bounds: IRect,
    pub actions: A11yActions,
    pub state: A11yState,
}

impl<const NAME_CAP: usize, const VALUE_CAP: usize> Default for A11yNode<NAME_CAP, VALUE_CAP> {
    fn default() -> Self {
        Self::empty()
    }
}

impl<const NAME_CAP: usize, const VALUE_CAP: usize> A11yNode<NAME_CAP, VALUE_CAP> {
    /// Returns a zeroed placeholder node.
    #[inline]
    pub const fn empty() -> Self {
        Self {
            id: 0,
            role: A11yRole::Unknown,
            name: FixedText::new(),
            value: FixedText::new(),
            bounds: IRect::EMPTY,
            actions: A11yActions::NONE,
            state: A11yState::NONE,
        }
    }

    /// Constructs a node with the given ID, role, name, and bounds.
    pub fn new(id: u32, role: A11yRole, name: &str, bounds: IRect) -> Self {
        let mut node = Self::empty();
        node.id = id;
        node.role = role;
        node.name.push_str(name);
        node.bounds = bounds;
        node
    }

    /// Sets the current semantic value text.
    pub fn with_value(mut self, value: &str) -> Self {
        self.value.clear();
        self.value.push_str(value);
        self
    }

    /// Sets the executable actions bitmask.
    #[inline]
    pub const fn with_actions(mut self, actions: A11yActions) -> Self {
        self.actions = actions;
        self
    }

    /// Sets the semantic state bitmask.
    #[inline]
    pub const fn with_state(mut self, state: A11yState) -> Self {
        self.state = state;
        self
    }
}

/// Fixed-capacity accessibility snapshot for a single frame.
///
/// Recording semantics during multi-strip rendering is safe: controls sharing
/// the same `id` update the existing entry instead of duplicating it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct A11ySnapshot<
    const MAX_NODES: usize = 32,
    const NAME_CAP: usize = 32,
    const VALUE_CAP: usize = 32,
> {
    nodes: [A11yNode<NAME_CAP, VALUE_CAP>; MAX_NODES],
    len: usize,
    dropped: usize,
    truncated_text: usize,
}

impl<const MAX_NODES: usize, const NAME_CAP: usize, const VALUE_CAP: usize> Default
    for A11ySnapshot<MAX_NODES, NAME_CAP, VALUE_CAP>
{
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_NODES: usize, const NAME_CAP: usize, const VALUE_CAP: usize>
    A11ySnapshot<MAX_NODES, NAME_CAP, VALUE_CAP>
{
    /// Creates an empty snapshot.
    #[inline]
    pub const fn new() -> Self {
        Self {
            nodes: [A11yNode::empty(); MAX_NODES],
            len: 0,
            dropped: 0,
            truncated_text: 0,
        }
    }

    /// Clears all recorded nodes and diagnostic counters for a new frame.
    #[inline]
    pub fn clear(&mut self) {
        self.len = 0;
        self.dropped = 0;
        self.truncated_text = 0;
    }

    /// Number of exposed nodes currently recorded.
    #[inline]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` if no exposed nodes have been recorded.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Maximum number of nodes this snapshot can hold.
    #[inline]
    pub const fn capacity(&self) -> usize {
        MAX_NODES
    }

    /// Number of non-hidden nodes dropped because capacity was exhausted.
    #[inline]
    pub const fn dropped(&self) -> usize {
        self.dropped
    }

    /// Number of `record_str` calls whose name or value exceeded buffer capacity.
    #[inline]
    pub const fn truncated_text(&self) -> usize {
        self.truncated_text
    }

    /// Returns `true` if at least one node was dropped due to capacity overflow.
    #[inline]
    pub const fn is_overflowed(&self) -> bool {
        self.dropped > 0
    }

    /// Slice of exposed semantic nodes in recording order.
    #[inline]
    pub fn nodes(&self) -> &[A11yNode<NAME_CAP, VALUE_CAP>] {
        &self.nodes[..self.len]
    }

    /// Returns the node at `index`, if present.
    #[inline]
    pub fn get(&self, index: usize) -> Option<&A11yNode<NAME_CAP, VALUE_CAP>> {
        self.nodes().get(index)
    }

    /// Finds an exposed node by its control ID.
    pub fn find_by_id(&self, id: u32) -> Option<&A11yNode<NAME_CAP, VALUE_CAP>> {
        self.nodes().iter().find(|n| n.id == id)
    }

    /// Records a semantic node into the snapshot.
    ///
    /// - Hidden nodes (`A11yState::HIDDEN`) are ignored and return `false`.
    /// - Disabled nodes (`A11yState::DISABLED`) have all executable actions cleared.
    /// - Existing nodes with the same `id` are updated in place (multi-strip dedup).
    /// - If capacity is full for a new `id`, `dropped` is incremented and `false` is returned.
    pub fn record(&mut self, mut node: A11yNode<NAME_CAP, VALUE_CAP>) -> bool {
        if node.state.is_hidden() {
            return false;
        }
        if node.state.is_disabled() {
            node.actions = A11yActions::NONE;
        }

        if let Some(existing) = self.nodes[..self.len].iter_mut().find(|n| n.id == node.id) {
            *existing = node;
            return true;
        }

        if self.len >= MAX_NODES {
            self.dropped = self.dropped.saturating_add(1);
            return false;
        }

        self.nodes[self.len] = node;
        self.len += 1;
        true
    }

    /// Convenience helper that builds a node from `&str` slices and tracks text truncation.
    #[allow(clippy::too_many_arguments)]
    pub fn record_str(
        &mut self,
        id: u32,
        role: A11yRole,
        name: &str,
        value: &str,
        bounds: IRect,
        actions: A11yActions,
        state: A11yState,
    ) -> bool {
        if state.is_hidden() {
            return false;
        }
        if name.len() > NAME_CAP || value.len() > VALUE_CAP {
            self.truncated_text = self.truncated_text.saturating_add(1);
        }
        let node = A11yNode::new(id, role, name, bounds)
            .with_value(value)
            .with_actions(actions)
            .with_state(state);
        self.record(node)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_strip_deduplicates_by_id() {
        let mut snap: A11ySnapshot<4, 24, 16> = A11ySnapshot::new();
        let bounds = IRect::new(10, 20, 80, 24);

        // Simulate 3 strip passes reporting the same button.
        for _ in 0..3 {
            assert!(snap.record_str(
                1,
                A11yRole::Button,
                "Save",
                "",
                bounds,
                A11yActions::PRESS.union(A11yActions::FOCUS),
                A11yState::FOCUSED,
            ));
        }

        assert_eq!(snap.len(), 1);
        assert_eq!(snap.dropped(), 0);
        let node = snap.find_by_id(1).unwrap();
        assert_eq!(node.role, A11yRole::Button);
        assert_eq!(node.name.as_str(), "Save");
        assert_eq!(node.bounds, bounds);
        assert!(node.actions.contains(A11yActions::PRESS));
        assert!(node.state.is_focused());
    }

    #[test]
    fn hidden_ignored_and_disabled_strips_actions() {
        let mut snap: A11ySnapshot<4, 24, 16> = A11ySnapshot::new();
        let b = IRect::new(0, 0, 50, 20);

        assert!(!snap.record_str(
            10,
            A11yRole::Button,
            "Secret",
            "",
            b,
            A11yActions::PRESS,
            A11yState::HIDDEN,
        ));
        assert_eq!(snap.len(), 0);
        assert_eq!(snap.find_by_id(10), None);

        assert!(snap.record_str(
            11,
            A11yRole::Slider,
            "Volume",
            "50%",
            b,
            A11yActions::INCREMENT.union(A11yActions::DECREMENT),
            A11yState::DISABLED,
        ));
        assert_eq!(snap.len(), 1);
        let node = snap.find_by_id(11).unwrap();
        assert!(node.actions.is_empty());
        assert!(node.state.is_disabled());
        assert_eq!(node.value.as_str(), "50%");
    }

    #[test]
    fn capacity_overflow_and_text_truncation_are_diagnosable() {
        let mut snap: A11ySnapshot<2, 8, 8> = A11ySnapshot::new();
        let b = IRect::new(0, 0, 40, 16);

        assert!(snap.record_str(1, A11yRole::Text, "OK", "1", b, A11yActions::NONE, A11yState::NONE));
        assert!(snap.record_str(
            2,
            A11yRole::Button,
            "VeryLongLabel",
            "0123456789",
            b,
            A11yActions::PRESS,
            A11yState::NONE,
        ));
        assert!(!snap.record_str(
            3,
            A11yRole::Toggle,
            "WiFi",
            "On",
            b,
            A11yActions::TOGGLE,
            A11yState::CHECKED,
        ));

        assert_eq!(snap.len(), 2);
        assert!(snap.is_overflowed());
        assert_eq!(snap.dropped(), 1);
        assert_eq!(snap.truncated_text(), 1);

        snap.clear();
        assert_eq!(snap.len(), 0);
        assert!(!snap.is_overflowed());
        assert_eq!(snap.dropped(), 0);
        assert_eq!(snap.truncated_text(), 0);
    }
}
