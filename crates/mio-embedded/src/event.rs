//! Explicit event consumption and zero-heap target-to-parent propagation.
//!
//! Mirrors `iced::event::Status` (`Captured` / `Ignored`) for embedded `#![no_std]`
//! widgets so focused children can consume confirm, directional, and shortcut events
//! without parent containers reacting twice.

/// Whether a widget or container handled an input event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum EventStatus {
    /// The event was not handled and may continue propagating to parent nodes.
    #[default]
    Ignored,
    /// The event was consumed; propagation must stop so parents do not react again.
    Captured,
}

impl EventStatus {
    /// Returns `true` when the event was consumed.
    #[inline]
    pub const fn is_captured(self) -> bool {
        matches!(self, Self::Captured)
    }

    /// Returns `true` when the event was not consumed.
    #[inline]
    pub const fn is_ignored(self) -> bool {
        matches!(self, Self::Ignored)
    }

    /// Combines two statuses, returning [`Self::Captured`] if either captured the event.
    #[inline]
    pub const fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::Captured, _) | (_, Self::Captured) => Self::Captured,
            _ => Self::Ignored,
        }
    }
}

/// Cardinal direction for keyboard, keypad, or encoder navigation events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum NavDirection {
    Up,
    Down,
    Left,
    Right,
}

/// Semantic UI event propagated from a focused target node toward its parent chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum UiEvent {
    /// Confirm / activate action (Enter, Space, encoder press).
    Confirm,
    /// Directional navigation or value adjustment.
    Direction(NavDirection),
    /// Application-defined shortcut action identifier.
    Shortcut(u16),
}

/// Lightweight node identifier used during event propagation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct NodeId(pub u32);

/// Node metadata stored in a fixed-capacity [`EventTree`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct EventNode {
    pub id: NodeId,
    pub parent: Option<NodeId>,
    pub enabled: bool,
    /// When `true`, events never bubble past this node to underlying parents.
    pub modal: bool,
}

impl EventNode {
    /// Creates an enabled, non-modal node.
    #[inline]
    pub const fn new(id: NodeId, parent: Option<NodeId>) -> Self {
        Self {
            id,
            parent,
            enabled: true,
            modal: false,
        }
    }

    /// Marks this node as enabled or disabled.
    #[inline]
    pub const fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Marks this node as a modal/overlay barrier that blocks bubbling to parents.
    #[inline]
    pub const fn with_modal(mut self, modal: bool) -> Self {
        self.modal = modal;
        self
    }
}

/// Outcome returned by [`EventTree::dispatch`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct EventDispatchResult {
    /// Final consumption status of the event.
    pub status: EventStatus,
    /// Node that returned [`EventStatus::Captured`], if any.
    pub handled_by: Option<NodeId>,
    /// Number of nodes invoked (enabled, alive) during dispatch.
    pub visited: usize,
    /// `true` if propagation stopped at a modal/overlay boundary before reaching root.
    pub blocked_by_modal: bool,
}

/// Fixed-capacity, zero-heap node table supporting safe target-to-parent event bubbling.
///
/// Handles:
/// - Explicit consumption via [`EventStatus::Captured`] vs [`EventStatus::Ignored`].
/// - Modal/overlay barriers preventing leakage to underlying parents.
/// - Skipping disabled nodes without consuming the event.
/// - Safe mutation (including node removal) inside event handlers without double dispatch.
#[derive(Debug, Clone, Copy)]
pub struct EventTree<const N: usize> {
    slots: [Option<EventNode>; N],
}

impl<const N: usize> Default for EventTree<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> EventTree<N> {
    /// Creates an empty fixed-capacity event tree.
    pub const fn new() -> Self {
        Self { slots: [None; N] }
    }

    /// Inserts or replaces a node. Returns `false` if the table is full and the ID is new.
    pub fn upsert(&mut self, node: EventNode) -> bool {
        if let Some(idx) = self.index_of(node.id) {
            self.slots[idx] = Some(node);
            return true;
        }
        for slot in &mut self.slots {
            if slot.is_none() {
                *slot = Some(node);
                return true;
            }
        }
        false
    }

    /// Removes a node by ID. Returns `true` if the node was present.
    pub fn remove(&mut self, id: NodeId) -> bool {
        if let Some(idx) = self.index_of(id) {
            self.slots[idx] = None;
            return true;
        }
        false
    }

    /// Updates the enabled state of a node. Returns `false` if not found.
    pub fn set_enabled(&mut self, id: NodeId, enabled: bool) -> bool {
        if let Some(idx) = self.index_of(id)
            && let Some(node) = self.slots[idx].as_mut()
        {
            node.enabled = enabled;
            return true;
        }
        false
    }

    /// Returns a copy of the node metadata if it is currently registered.
    #[inline]
    pub fn get(&self, id: NodeId) -> Option<EventNode> {
        self.index_of(id).and_then(|idx| self.slots[idx])
    }

    fn index_of(&self, id: NodeId) -> Option<usize> {
        self.slots
            .iter()
            .position(|slot| slot.is_some_and(|n| n.id == id))
    }

    /// Dispatches `event` starting at `target` and bubbling up `parent` links.
    ///
    /// Stops immediately when a handler returns [`EventStatus::Captured`], when a modal
    /// boundary is reached, when the chain ends, or if a cycle is detected.
    /// Disabled nodes are skipped. Nodes removed by a handler are never dispatched to again.
    pub fn dispatch(
        &mut self,
        target: NodeId,
        event: UiEvent,
        mut handler: impl FnMut(&mut Self, NodeId, UiEvent) -> EventStatus,
    ) -> EventDispatchResult {
        let mut current = Some(target);
        let mut visited_ids: [Option<NodeId>; N] = [None; N];
        let mut seen_count = 0usize;
        let mut result = EventDispatchResult::default();

        while let Some(id) = current {
            if seen_count >= N || visited_ids[..seen_count].contains(&Some(id)) {
                break;
            }
            visited_ids[seen_count] = Some(id);
            seen_count += 1;

            let Some(node) = self.get(id) else {
                break;
            };
            let next_parent = node.parent;
            let is_modal = node.modal;

            if node.enabled {
                result.visited += 1;
                let status = handler(self, id, event);
                if status.is_captured() {
                    result.status = EventStatus::Captured;
                    result.handled_by = Some(id);
                    return result;
                }
            }

            if is_modal {
                result.blocked_by_modal = true;
                return result;
            }

            current = next_parent;
        }

        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: NodeId = NodeId(1);
    const MODAL: NodeId = NodeId(2);
    const CHILD: NodeId = NodeId(3);
    const GRANDCHILD: NodeId = NodeId(4);

    #[test]
    fn event_status_helpers() {
        assert!(EventStatus::Captured.is_captured());
        assert!(!EventStatus::Captured.is_ignored());
        assert!(EventStatus::Ignored.is_ignored());
        assert_eq!(
            EventStatus::Ignored.merge(EventStatus::Captured),
            EventStatus::Captured
        );
        assert_eq!(
            EventStatus::Ignored.merge(EventStatus::Ignored),
            EventStatus::Ignored
        );
    }

    #[test]
    fn focused_direction_key_consumed_once_stops_parent() {
        let mut tree: EventTree<8> = EventTree::new();
        assert!(tree.upsert(EventNode::new(ROOT, None)));
        assert!(tree.upsert(EventNode::new(CHILD, Some(ROOT))));

        let mut child_hits = 0;
        let mut root_hits = 0;

        let res = tree.dispatch(CHILD, UiEvent::Direction(NavDirection::Right), |_, id, ev| {
            assert_eq!(ev, UiEvent::Direction(NavDirection::Right));
            if id == CHILD {
                child_hits += 1;
                EventStatus::Captured
            } else {
                root_hits += 1;
                EventStatus::Ignored
            }
        });

        assert_eq!(res.status, EventStatus::Captured);
        assert_eq!(res.handled_by, Some(CHILD));
        assert_eq!(res.visited, 1);
        assert!(!res.blocked_by_modal);
        assert_eq!(child_hits, 1);
        assert_eq!(root_hits, 0);
    }

    #[test]
    fn unhandled_event_bubbles_to_parent() {
        let mut tree: EventTree<8> = EventTree::new();
        assert!(tree.upsert(EventNode::new(ROOT, None)));
        assert!(tree.upsert(EventNode::new(CHILD, Some(ROOT))));

        let mut calls = [NodeId(0); 2];
        let mut call_len = 0;

        let res = tree.dispatch(CHILD, UiEvent::Shortcut(42), |_, id, _| {
            calls[call_len] = id;
            call_len += 1;
            if id == ROOT {
                EventStatus::Captured
            } else {
                EventStatus::Ignored
            }
        });

        assert_eq!(res.status, EventStatus::Captured);
        assert_eq!(res.handled_by, Some(ROOT));
        assert_eq!(res.visited, 2);
        assert_eq!(&calls[..call_len], &[CHILD, ROOT]);
    }

    #[test]
    fn modal_blocks_bubbling_to_underlying_parent() {
        let mut tree: EventTree<8> = EventTree::new();
        assert!(tree.upsert(EventNode::new(ROOT, None)));
        assert!(tree.upsert(EventNode::new(MODAL, Some(ROOT)).with_modal(true)));
        assert!(tree.upsert(EventNode::new(CHILD, Some(MODAL))));

        let mut root_hits = 0;
        let res = tree.dispatch(CHILD, UiEvent::Confirm, |_, id, _| {
            if id == ROOT {
                root_hits += 1;
            }
            EventStatus::Ignored
        });

        assert_eq!(res.status, EventStatus::Ignored);
        assert_eq!(res.handled_by, None);
        assert!(res.blocked_by_modal);
        assert_eq!(res.visited, 2);
        assert_eq!(root_hits, 0);
    }

    #[test]
    fn disabled_node_is_skipped() {
        let mut tree: EventTree<8> = EventTree::new();
        assert!(tree.upsert(EventNode::new(ROOT, None)));
        assert!(tree.upsert(EventNode::new(CHILD, Some(ROOT)).with_enabled(false)));

        let mut child_hits = 0;
        let mut root_hits = 0;
        let res = tree.dispatch(CHILD, UiEvent::Confirm, |_, id, _| {
            if id == CHILD {
                child_hits += 1;
                EventStatus::Captured
            } else {
                root_hits += 1;
                EventStatus::Captured
            }
        });

        assert_eq!(res.status, EventStatus::Captured);
        assert_eq!(res.handled_by, Some(ROOT));
        assert_eq!(res.visited, 1);
        assert_eq!(child_hits, 0);
        assert_eq!(root_hits, 1);
    }

    #[test]
    fn removing_node_during_handler_does_not_double_dispatch() {
        let mut tree: EventTree<8> = EventTree::new();
        assert!(tree.upsert(EventNode::new(ROOT, None)));
        assert!(tree.upsert(EventNode::new(CHILD, Some(ROOT))));
        assert!(tree.upsert(EventNode::new(GRANDCHILD, Some(CHILD))));

        let mut child_hits = 0;
        let mut root_hits = 0;
        let res = tree.dispatch(GRANDCHILD, UiEvent::Confirm, |t, id, _| {
            if id == GRANDCHILD {
                // Remove parent CHILD while handling GRANDCHILD.
                assert!(t.remove(CHILD));
                return EventStatus::Ignored;
            }
            if id == CHILD {
                child_hits += 1;
            } else if id == ROOT {
                root_hits += 1;
            }
            EventStatus::Ignored
        });

        assert_eq!(res.status, EventStatus::Ignored);
        assert_eq!(child_hits, 0);
        assert_eq!(root_hits, 0);
        assert_eq!(res.visited, 1);
    }
}
