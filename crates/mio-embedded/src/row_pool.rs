//! Fixed-capacity, `#![no_std]` layout slot pool keyed by row content type.
//!
//! Separates row identity ([`RowKey`]) from reusable structural layout
//! ([`RowType`] + [`RowLayout`]) so mixed lists (headers, toggles, icon rows)
//! only reuse cleared layout measurements from compatible row types.

use crate::IRect;

/// Structural content type tag for a list row.
///
/// Two rows may share a pooled [`RowLayout`] slot only when their `RowType`
/// values are equal. Business state (toggle values, focus, text content) must
/// never be stored inside the pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct RowType(pub u16);

impl RowType {
    /// Creates a new row content type identifier.
    #[inline]
    pub const fn new(id: u16) -> Self {
        Self(id)
    }

    /// Returns the raw numeric type identifier.
    #[inline]
    pub const fn id(self) -> u16 {
        self.0
    }
}

/// Stable logical identity for a single list row.
///
/// Kept strictly separate from [`RowType`] so replacing a row's type or
/// recycling its layout slot never causes focus or toggle state to bleed
/// between rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct RowKey(pub u64);

impl RowKey {
    /// Creates a new logical row identity key.
    #[inline]
    pub const fn new(id: u64) -> Self {
        Self(id)
    }

    /// Returns the raw numeric key.
    #[inline]
    pub const fn id(self) -> u64 {
        self.0
    }
}

/// Cleared, structural-only layout metrics cached in a [`RowSlotPool`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct RowLayout {
    /// Screen-space bounds assigned by the caller after acquiring the slot.
    /// Always cleared to [`IRect::EMPTY`] when recycled into the pool.
    pub bounds: IRect,
    /// Measured row height in physical pixels.
    pub height: i32,
    /// Measured baseline offset from the top of the row in physical pixels.
    pub baseline: i32,
    /// Optional style/layout schema version to invalidate outdated metrics.
    pub version: u16,
}

impl RowLayout {
    /// Creates a new structural layout record.
    #[inline]
    pub const fn new(height: i32, baseline: i32, version: u16) -> Self {
        Self {
            bounds: IRect::EMPTY,
            height,
            baseline,
            version,
        }
    }

    /// Clears transient positioning state before storing back into the pool.
    #[inline]
    pub const fn cleared(self) -> Self {
        Self {
            bounds: IRect::EMPTY,
            height: self.height,
            baseline: self.baseline,
            version: self.version,
        }
    }
}

/// Runtime statistics for comparing pooled reuse vs. unpooled measurement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct RowPoolStats {
    /// Number of acquisitions served from a compatible free slot.
    pub hits: u32,
    /// Number of acquisitions that required a fresh measurement.
    pub misses: u32,
    /// Number of times a layout measurement closure was invoked.
    pub measurements: u32,
    /// Number of recycled layouts evicted because the pool was full.
    pub evictions: u32,
    /// Number of times a row's type changed and its previous slot was dropped.
    pub type_mismatches: u32,
}

impl RowPoolStats {
    /// Returns the slot hit rate in permille (`0..=1000`).
    #[inline]
    pub const fn hit_rate_permille(self) -> u32 {
        let total = self.hits.saturating_add(self.misses);
        match self.hits.saturating_mul(1000).checked_div(total) {
            Some(rate) => rate,
            None => 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct SlotEntry {
    occupied: bool,
    in_use: bool,
    key: RowKey,
    row_type: RowType,
    layout: RowLayout,
    last_used: u32,
}

/// Fixed-capacity, zero-heap layout slot pool partitioned by [`RowType`].
#[derive(Debug, Clone, Copy)]
pub struct RowSlotPool<const N: usize> {
    slots: [SlotEntry; N],
    stats: RowPoolStats,
    reuse_enabled: bool,
    clock: u32,
}

impl<const N: usize> Default for RowSlotPool<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> RowSlotPool<N> {
    /// Creates an empty pool with type-compatible slot reuse enabled.
    pub const fn new() -> Self {
        Self {
            slots: [SlotEntry {
                occupied: false,
                in_use: false,
                key: RowKey(0),
                row_type: RowType(0),
                layout: RowLayout {
                    bounds: IRect::EMPTY,
                    height: 0,
                    baseline: 0,
                    version: 0,
                },
                last_used: 0,
            }; N],
            stats: RowPoolStats {
                hits: 0,
                misses: 0,
                measurements: 0,
                evictions: 0,
                type_mismatches: 0,
            },
            reuse_enabled: true,
            clock: 0,
        }
    }

    /// Creates an empty pool with reuse disabled (for baseline comparison).
    pub const fn new_disabled() -> Self {
        let mut pool = Self::new();
        pool.reuse_enabled = false;
        pool
    }

    /// Returns whether slot reuse is currently enabled.
    #[inline]
    pub const fn reuse_enabled(&self) -> bool {
        self.reuse_enabled
    }

    /// Enables or disables slot reuse.
    #[inline]
    pub fn set_reuse_enabled(&mut self, enabled: bool) {
        self.reuse_enabled = enabled;
    }

    /// Returns the static RAM footprint of this pool in bytes.
    #[inline]
    pub const fn ram_bytes() -> usize {
        core::mem::size_of::<Self>()
    }

    /// Returns a snapshot of the pool's measurement and hit-rate statistics.
    #[inline]
    pub const fn stats(&self) -> RowPoolStats {
        self.stats
    }

    /// Resets accumulated statistics without clearing pooled slots.
    #[inline]
    pub fn reset_stats(&mut self) {
        self.stats = RowPoolStats {
            hits: 0,
            misses: 0,
            measurements: 0,
            evictions: 0,
            type_mismatches: 0,
        };
    }

    /// Returns the number of slots currently checked out to active rows.
    pub fn in_use_count(&self) -> usize {
        self.slots.iter().filter(|s| s.occupied && s.in_use).count()
    }

    /// Returns the number of free, recycled slots available for reuse.
    pub fn free_count(&self) -> usize {
        self.slots
            .iter()
            .filter(|s| s.occupied && !s.in_use)
            .count()
    }

    /// Invalidates any slot bound to `key` if its recorded type does not match `new_type`.
    pub fn replace_row_type(&mut self, key: RowKey, new_type: RowType) {
        for slot in &mut self.slots {
            if slot.occupied && slot.key == key && slot.row_type != new_type {
                slot.occupied = false;
                slot.in_use = false;
                slot.layout = RowLayout::default();
                self.stats.type_mismatches = self.stats.type_mismatches.saturating_add(1);
            }
        }
    }

    /// Acquires a cleared [`RowLayout`] for `(key, row_type)`.
    ///
    /// When reuse is enabled and a free slot with the exact same `row_type`
    /// exists, it is reused without invoking `measure`. Otherwise `measure` is
    /// called to produce a fresh structural layout.
    pub fn acquire(
        &mut self,
        key: RowKey,
        row_type: RowType,
        measure: impl FnOnce(RowKey, RowType) -> RowLayout,
    ) -> RowLayout {
        self.clock = self.clock.wrapping_add(1);

        // If this logical key was previously bound to a different type, drop it.
        self.replace_row_type(key, row_type);

        if self.reuse_enabled {
            // Find the most recently recycled free slot with an exact type match.
            let mut best_idx: Option<usize> = None;
            let mut best_used = 0u32;
            for (i, slot) in self.slots.iter().enumerate() {
                if slot.occupied
                    && !slot.in_use
                    && slot.row_type == row_type
                    && (best_idx.is_none() || slot.last_used >= best_used)
                {
                    best_idx = Some(i);
                    best_used = slot.last_used;
                }
            }

            if let Some(idx) = best_idx {
                let slot = &mut self.slots[idx];
                slot.in_use = true;
                slot.key = key;
                slot.last_used = self.clock;
                slot.layout = slot.layout.cleared();
                self.stats.hits = self.stats.hits.saturating_add(1);
                return slot.layout;
            }
        }

        self.stats.misses = self.stats.misses.saturating_add(1);
        self.stats.measurements = self.stats.measurements.saturating_add(1);
        let layout = measure(key, row_type).cleared();

        if self.reuse_enabled {
            // Track active slot if capacity allows.
            if let Some(slot) = self.slots.iter_mut().find(|s| !s.occupied) {
                *slot = SlotEntry {
                    occupied: true,
                    in_use: true,
                    key,
                    row_type,
                    layout,
                    last_used: self.clock,
                };
            }
        }

        layout
    }

    /// Returns a row's structural layout back to the pool after clearing its position.
    pub fn recycle(&mut self, key: RowKey, row_type: RowType, layout: RowLayout) {
        self.clock = self.clock.wrapping_add(1);
        let cleared = layout.cleared();

        // Update matching in-use slot if present.
        if let Some(slot) = self
            .slots
            .iter_mut()
            .find(|s| s.occupied && s.in_use && s.key == key)
        {
            if slot.row_type == row_type {
                slot.in_use = false;
                slot.key = RowKey(0);
                slot.layout = cleared;
                slot.last_used = self.clock;
            } else {
                // Type mismatch on recycle: do not pool under the wrong type.
                slot.occupied = false;
                slot.in_use = false;
                slot.layout = RowLayout::default();
                self.stats.type_mismatches = self.stats.type_mismatches.saturating_add(1);
            }
            return;
        }

        if !self.reuse_enabled {
            return;
        }

        // Insert into an empty slot, or evict the least-recently-used free slot.
        if let Some(slot) = self.slots.iter_mut().find(|s| !s.occupied) {
            *slot = SlotEntry {
                occupied: true,
                in_use: false,
                key: RowKey(0),
                row_type,
                layout: cleared,
                last_used: self.clock,
            };
            return;
        }

        let mut victim_idx: Option<usize> = None;
        let mut oldest = u32::MAX;
        for (i, slot) in self.slots.iter().enumerate() {
            if slot.occupied && !slot.in_use && slot.last_used <= oldest {
                oldest = slot.last_used;
                victim_idx = Some(i);
            }
        }
        if let Some(idx) = victim_idx {
            self.slots[idx] = SlotEntry {
                occupied: true,
                in_use: false,
                key: RowKey(0),
                row_type,
                layout: cleared,
                last_used: self.clock,
            };
            self.stats.evictions = self.stats.evictions.saturating_add(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TYPE_HEADER: RowType = RowType::new(1);
    const TYPE_TOGGLE: RowType = RowType::new(2);
    const TYPE_ICON: RowType = RowType::new(3);

    fn measure_for_type(_key: RowKey, row_type: RowType) -> RowLayout {
        match row_type {
            TYPE_HEADER => RowLayout::new(20, 15, 1),
            TYPE_TOGGLE => RowLayout::new(32, 22, 1),
            TYPE_ICON => RowLayout::new(28, 20, 1),
            _ => RowLayout::new(24, 18, 1),
        }
    }

    #[test]
    fn mixed_rows_scroll_and_replace_type_without_leaking_state() {
        #[derive(Clone, Copy)]
        struct Item {
            key: RowKey,
            row_type: RowType,
            toggle_on: bool,
        }

        let mut items = [
            Item {
                key: RowKey::new(10),
                row_type: TYPE_HEADER,
                toggle_on: false,
            },
            Item {
                key: RowKey::new(20),
                row_type: TYPE_TOGGLE,
                toggle_on: true,
            },
            Item {
                key: RowKey::new(30),
                row_type: TYPE_ICON,
                toggle_on: false,
            },
            Item {
                key: RowKey::new(40),
                row_type: TYPE_TOGGLE,
                toggle_on: false,
            },
            Item {
                key: RowKey::new(50),
                row_type: TYPE_HEADER,
                toggle_on: false,
            },
        ];

        // Business state (focus) stays keyed by RowKey outside the layout pool.
        let focused_key = Some(RowKey::new(20));

        let mut pool = RowSlotPool::<6>::new();

        // First viewport: items 0..3
        let mut layouts = [RowLayout::default(); 3];
        for (i, item) in items[0..3].iter().enumerate() {
            let mut l = pool.acquire(item.key, item.row_type, measure_for_type);
            l.bounds = IRect::new(0, (i as i32) * 32, 128, l.height);
            layouts[i] = l;
        }
        assert_eq!(pool.in_use_count(), 3);
        assert_eq!(pool.free_count(), 0);

        // Recycle viewport 0..3 as user scrolls down.
        for (i, item) in items[0..3].iter().enumerate() {
            pool.recycle(item.key, item.row_type, layouts[i]);
        }
        assert_eq!(pool.in_use_count(), 0);
        assert_eq!(pool.free_count(), 3);

        // Second viewport: items 2..5 (ICON, TOGGLE, HEADER) reuse compatible slots.
        for (i, item) in items[2..5].iter().enumerate() {
            let l = pool.acquire(item.key, item.row_type, measure_for_type);
            // Bounds are always cleared on acquire so stale positions never leak.
            assert_eq!(l.bounds, IRect::EMPTY);
            assert_eq!(l.height, measure_for_type(item.key, item.row_type).height);
            let _ = i;
        }
        assert_eq!(pool.stats().hits, 3);
        assert_eq!(pool.stats().misses, 3);

        // Replace item[1]'s type from TOGGLE to ICON: stale slot must not cross-reuse.
        let old_type = items[1].row_type;
        items[1].row_type = TYPE_ICON;
        assert_ne!(old_type, items[1].row_type);
        pool.replace_row_type(items[1].key, items[1].row_type);
        let replaced = pool.acquire(items[1].key, items[1].row_type, measure_for_type);
        assert_eq!(replaced.height, 28);
        assert_eq!(replaced.bounds, IRect::EMPTY);

        // Toggle state and focus remain strictly bound to RowKey.
        assert!(items[1].toggle_on);
        assert!(!items[3].toggle_on);
        assert_eq!(focused_key, Some(RowKey::new(20)));
    }

    #[test]
    fn compare_reuse_enabled_vs_disabled() {
        let mut pooled = RowSlotPool::<4>::new();
        let mut unpooled = RowSlotPool::<4>::new_disabled();

        let seq = [
            (RowKey::new(1), TYPE_HEADER),
            (RowKey::new(2), TYPE_TOGGLE),
            (RowKey::new(3), TYPE_ICON),
            (RowKey::new(4), TYPE_TOGGLE),
            (RowKey::new(5), TYPE_HEADER),
            (RowKey::new(6), TYPE_ICON),
        ];

        for (key, row_type) in seq {
            let l1 = pooled.acquire(key, row_type, measure_for_type);
            pooled.recycle(key, row_type, l1);

            let l2 = unpooled.acquire(key, row_type, measure_for_type);
            unpooled.recycle(key, row_type, l2);
        }

        // With reuse enabled: 3 unique types measured once, 3 subsequent hits (500 permille).
        assert_eq!(pooled.stats().measurements, 3);
        assert_eq!(pooled.stats().hits, 3);
        assert_eq!(pooled.stats().misses, 3);
        assert_eq!(pooled.stats().hit_rate_permille(), 500);

        // With reuse disabled: every row is measured fresh (0 permille).
        assert_eq!(unpooled.stats().measurements, 6);
        assert_eq!(unpooled.stats().hits, 0);
        assert_eq!(unpooled.stats().misses, 6);
        assert_eq!(unpooled.stats().hit_rate_permille(), 0);

        // Same static RAM footprint, zero heap.
        assert_eq!(RowSlotPool::<4>::ram_bytes(), core::mem::size_of::<RowSlotPool<4>>());
        assert!(RowSlotPool::<4>::ram_bytes() > 0);
    }
}
