//! Bounded, zero-heap batch property invalidation for `no_std` UI frames.
//!
//! Tracks property mutations during a single frame using a fixed-capacity table.
//! Repeated mutations to the same `(node, property)` are coalesced to compare only
//! the initial value against the final value:
//!
//! - `A -> B -> A` within the same frame produces no repaint and no relayout.
//! - [`PropertyKind::PaintOnly`] changes (such as color or opacity) schedule a
//!   repaint without triggering layout measurement.
//! - [`PropertyKind::LayoutAffecting`] changes (such as text width or padding)
//!   schedule both relayout of the affected container(s) and repaint.
//! - When distinct tracked mutations exceed capacity `N`, the set latches into
//!   overflow mode and [`PropertyChangeSet::flush`] returns a full-update plan.

/// Identifier for a UI node participating in invalidation.
pub type NodeId = u32;

/// Identifier for a property belonging to a node.
pub type PropertyId = u16;

/// Classification of how a property mutation affects the frame pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum PropertyKind {
    /// Visual-only mutation (e.g. color, border tint, opacity).
    /// Requires repainting the node without re-measuring layout.
    PaintOnly,
    /// Geometry or content-size mutation (e.g. text width, font size, padding).
    /// Requires re-measuring the node and relevant ancestor container(s).
    LayoutAffecting,
}

/// Compact `Copy` fingerprint of a property value for final-value comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ValueDigest(pub u64);

impl ValueDigest {
    /// Wraps a raw `u64` scalar value.
    #[inline]
    pub const fn from_u64(value: u64) -> Self {
        Self(value)
    }

    /// Wraps a raw `u32` value (e.g. packed color or pixel dimension).
    #[inline]
    pub const fn from_u32(value: u32) -> Self {
        Self(value as u64)
    }

    /// Computes a deterministic 64-bit FNV-1a digest over a byte slice.
    ///
    /// Suitable for comparing strings or variable-length buffers in `no_std`
    /// without allocating.
    #[inline]
    pub const fn from_bytes(bytes: &[u8]) -> Self {
        const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
        const FNV_PRIME: u64 = 0x0100_0000_01b3;
        let mut hash = FNV_OFFSET_BASIS;
        let mut i = 0;
        while i < bytes.len() {
            hash ^= bytes[i] as u64;
            hash = hash.wrapping_mul(FNV_PRIME);
            i += 1;
        }
        Self(hash)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Entry {
    node: NodeId,
    property: PropertyId,
    kind: PropertyKind,
    initial: ValueDigest,
    current: ValueDigest,
}

impl Entry {
    const EMPTY: Self = Self {
        node: 0,
        property: 0,
        kind: PropertyKind::PaintOnly,
        initial: ValueDigest(0),
        current: ValueDigest(0),
    };
}

/// Result of flushing a [`PropertyChangeSet`].
///
/// Deduplicates nodes into paint-only and layout-affecting buckets. If the source
/// change set overflowed its fixed capacity, [`Self::full_update`] is `true` and
/// the caller should fall back to a full relayout and repaint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidationPlan<const N: usize> {
    pub full_update: bool,
    paint_nodes: [NodeId; N],
    paint_len: usize,
    layout_nodes: [NodeId; N],
    layout_len: usize,
}

impl<const N: usize> Default for InvalidationPlan<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> InvalidationPlan<N> {
    /// Creates an empty invalidation plan.
    pub const fn new() -> Self {
        Self {
            full_update: false,
            paint_nodes: [0; N],
            paint_len: 0,
            layout_nodes: [0; N],
            layout_len: 0,
        }
    }

    /// Returns a plan requesting a full relayout and repaint.
    pub const fn full() -> Self {
        Self {
            full_update: true,
            paint_nodes: [0; N],
            paint_len: 0,
            layout_nodes: [0; N],
            layout_len: 0,
        }
    }

    /// Returns `true` when no refresh or layout measurement is needed.
    #[inline]
    pub fn is_empty(&self) -> bool {
        !self.full_update && self.paint_len == 0 && self.layout_len == 0
    }

    /// Returns `true` when at least one layout-affecting change or overflow occurred.
    #[inline]
    pub fn needs_relayout(&self) -> bool {
        self.full_update || self.layout_len > 0
    }

    /// Returns `true` when at least one repaint or overflow occurred.
    #[inline]
    pub fn needs_repaint(&self) -> bool {
        self.full_update || self.paint_len > 0 || self.layout_len > 0
    }

    /// Nodes requiring repaint only (not layout re-measurement).
    #[inline]
    pub fn paint_nodes(&self) -> &[NodeId] {
        &self.paint_nodes[..self.paint_len]
    }

    /// Nodes requiring layout re-measurement (and subsequent repaint).
    #[inline]
    pub fn layout_nodes(&self) -> &[NodeId] {
        &self.layout_nodes[..self.layout_len]
    }

    fn push_paint(&mut self, node: NodeId) {
        if self.paint_nodes[..self.paint_len].contains(&node) {
            return;
        }
        if self.paint_len < N {
            self.paint_nodes[self.paint_len] = node;
            self.paint_len += 1;
        } else {
            self.full_update = true;
        }
    }

    fn push_layout(&mut self, node: NodeId) {
        if self.layout_nodes[..self.layout_len].contains(&node) {
            return;
        }
        if self.layout_len < N {
            self.layout_nodes[self.layout_len] = node;
            self.layout_len += 1;
        } else {
            self.full_update = true;
        }
    }
}

/// Fixed-capacity batch collector for per-frame property updates.
///
/// Repeated updates to the same `(node, property)` are coalesced in place so that
/// only the net change from the initial value to the final value is dispatched on
/// [`Self::flush`]. If more than `N` distinct `(node, property)` pairs are mutated
/// in a single frame, the set overflows and flushes as a full update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PropertyChangeSet<const N: usize> {
    entries: [Entry; N],
    len: usize,
    overflow: bool,
}

impl<const N: usize> Default for PropertyChangeSet<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> PropertyChangeSet<N> {
    /// Creates an empty bounded property change set.
    pub const fn new() -> Self {
        Self {
            entries: [Entry::EMPTY; N],
            len: 0,
            overflow: false,
        }
    }

    /// Clears all recorded mutations and resets the overflow flag.
    #[inline]
    pub fn clear(&mut self) {
        self.len = 0;
        self.overflow = false;
    }

    /// Returns the number of distinct `(node, property)` keys currently tracked.
    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` if no mutations are tracked and overflow has not occurred.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0 && !self.overflow
    }

    /// Returns `true` if capacity `N` was exceeded since the last [`Self::clear`] or [`Self::flush`].
    #[inline]
    pub fn is_overflowed(&self) -> bool {
        self.overflow
    }

    /// Records a mutation from `old` to `new` for `(node, property)`.
    ///
    /// If `(node, property)` is already tracked, its original `initial` value is
    /// preserved and `current` is updated to `new`. If the property classification
    /// escalates from [`PropertyKind::PaintOnly`] to [`PropertyKind::LayoutAffecting`],
    /// the entry is upgraded to `LayoutAffecting`.
    pub fn record(
        &mut self,
        node: NodeId,
        property: PropertyId,
        kind: PropertyKind,
        old: ValueDigest,
        new: ValueDigest,
    ) {
        if self.overflow {
            return;
        }
        if N == 0 {
            if old != new {
                self.overflow = true;
            }
            return;
        }

        // Coalesce repeated notifications for the same (node, property).
        for entry in &mut self.entries[..self.len] {
            if entry.node == node && entry.property == property {
                entry.current = new;
                if matches!(kind, PropertyKind::LayoutAffecting) {
                    entry.kind = PropertyKind::LayoutAffecting;
                }
                return;
            }
        }

        if old == new {
            return;
        }

        if self.len < N {
            self.entries[self.len] = Entry {
                node,
                property,
                kind,
                initial: old,
                current: new,
            };
            self.len += 1;
        } else {
            self.overflow = true;
        }
    }

    /// Convenience helper to record a `u32` property change (e.g. color or pixel size).
    #[inline]
    pub fn record_u32(
        &mut self,
        node: NodeId,
        property: PropertyId,
        kind: PropertyKind,
        old: u32,
        new: u32,
    ) {
        self.record(
            node,
            property,
            kind,
            ValueDigest::from_u32(old),
            ValueDigest::from_u32(new),
        );
    }

    /// Convenience helper to record a byte-slice property change (e.g. text content).
    #[inline]
    pub fn record_bytes(
        &mut self,
        node: NodeId,
        property: PropertyId,
        kind: PropertyKind,
        old: &[u8],
        new: &[u8],
    ) {
        self.record(
            node,
            property,
            kind,
            ValueDigest::from_bytes(old),
            ValueDigest::from_bytes(new),
        );
    }

    /// Evaluates net final-value changes into an [`InvalidationPlan`] and clears `self`.
    pub fn flush(&mut self) -> InvalidationPlan<N> {
        if self.overflow {
            self.clear();
            return InvalidationPlan::full();
        }

        let mut plan = InvalidationPlan::new();
        for entry in &self.entries[..self.len] {
            if entry.initial == entry.current {
                continue;
            }
            match entry.kind {
                PropertyKind::PaintOnly => plan.push_paint(entry.node),
                PropertyKind::LayoutAffecting => plan.push_layout(entry.node),
            }
        }
        self.clear();
        plan
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROP_COLOR: PropertyId = 1;
    const PROP_TEXT: PropertyId = 2;
    const PROP_PADDING: PropertyId = 3;

    #[test]
    fn color_change_repaints_without_relayout() {
        let mut batch = PropertyChangeSet::<8>::new();
        batch.record_u32(10, PROP_COLOR, PropertyKind::PaintOnly, 0x0011_2233, 0x0044_5566);

        let plan = batch.flush();
        assert!(!plan.full_update);
        assert!(plan.needs_repaint());
        assert!(!plan.needs_relayout());
        assert_eq!(plan.paint_nodes(), &[10]);
        assert!(plan.layout_nodes().is_empty());
        assert!(batch.is_empty());
    }

    #[test]
    fn a_to_b_to_a_produces_no_refresh() {
        let mut batch = PropertyChangeSet::<8>::new();
        batch.record_u32(7, PROP_COLOR, PropertyKind::PaintOnly, 0xAAAA, 0xBBBB);
        batch.record_u32(7, PROP_COLOR, PropertyKind::PaintOnly, 0xBBBB, 0xAAAA);

        let plan = batch.flush();
        assert!(plan.is_empty());
        assert!(!plan.full_update);
        assert!(!plan.needs_repaint());
        assert!(!plan.needs_relayout());
    }

    #[test]
    fn text_width_change_remeasures_container() {
        let mut batch = PropertyChangeSet::<8>::new();
        batch.record_bytes(3, PROP_TEXT, PropertyKind::LayoutAffecting, b"OK", b"Confirm Action");

        let plan = batch.flush();
        assert!(!plan.full_update);
        assert!(plan.needs_relayout());
        assert!(plan.needs_repaint());
        assert_eq!(plan.layout_nodes(), &[3]);
        assert!(plan.paint_nodes().is_empty());
    }

    #[test]
    fn repeated_notifications_coalesce_and_deduplicate_nodes() {
        let mut batch = PropertyChangeSet::<8>::new();
        // Same node, same property mutated 3 times -> net change A -> D.
        batch.record_u32(5, PROP_COLOR, PropertyKind::PaintOnly, 1, 2);
        batch.record_u32(5, PROP_COLOR, PropertyKind::PaintOnly, 2, 3);
        batch.record_u32(5, PROP_COLOR, PropertyKind::PaintOnly, 3, 4);
        // Same node, another paint-only property -> node 5 appears once.
        batch.record_u32(5, PROP_PADDING, PropertyKind::PaintOnly, 10, 12);

        let plan = batch.flush();
        assert_eq!(batch.len(), 0);
        assert_eq!(plan.paint_nodes(), &[5]);
        assert!(!plan.needs_relayout());
    }

    #[test]
    fn overflow_falls_back_to_full_update() {
        let mut batch = PropertyChangeSet::<2>::new();
        batch.record_u32(1, PROP_COLOR, PropertyKind::PaintOnly, 0, 1);
        batch.record_u32(2, PROP_COLOR, PropertyKind::PaintOnly, 0, 1);
        assert!(!batch.is_overflowed());

        // Third distinct (node, property) overflows capacity 2.
        batch.record_u32(3, PROP_COLOR, PropertyKind::PaintOnly, 0, 1);
        assert!(batch.is_overflowed());

        let plan = batch.flush();
        assert!(plan.full_update);
        assert!(plan.needs_relayout());
        assert!(plan.needs_repaint());
        assert!(!batch.is_overflowed());
        assert!(batch.is_empty());
    }

    #[test]
    fn kind_escalation_upgrades_to_layout_affecting() {
        let mut batch = PropertyChangeSet::<4>::new();
        batch.record_u32(9, PROP_TEXT, PropertyKind::PaintOnly, 10, 20);
        batch.record_u32(9, PROP_TEXT, PropertyKind::LayoutAffecting, 20, 30);

        let plan = batch.flush();
        assert!(plan.needs_relayout());
        assert_eq!(plan.layout_nodes(), &[9]);
    }
}
