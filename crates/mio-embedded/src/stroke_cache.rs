//! Two-generation eviction cache for variable-length stroke and icon masks.
//!
//! Inspired by `cpui-render`'s `Generations` cache, adapted for `#![no_std]`
//! zero-heap targets:
//! - The caller supplies two fixed byte arenas (`new` and `old`) and a fixed
//!   slot count `SLOTS`.
//! - Entries reused from `old` are promoted into `new` without maintaining a
//!   full LRU linked list.
//! - Entries larger than a single generation arena bypass the cache entirely
//!   so the hard byte budget is never exceeded (no desktop `FRAME_SLACK`
//!   expansion multiplier).
//! - Kept separate from glyph caches (`#23`).

/// Lookup key for a rasterized icon outline or stroke mask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct StrokeMaskKey {
    /// Icon or shape identifier.
    pub icon_id: u32,
    /// Target mask size in pixels.
    pub size_px: u16,
    /// Stroke width encoded as Q8.8 fixed-point.
    pub stroke_q8: u16,
    /// Rotation angle encoded as Q8.8 fixed-point.
    pub rotation_q8: u16,
}

impl StrokeMaskKey {
    /// Constructs a new stroke mask key.
    #[inline]
    pub const fn new(icon_id: u32, size_px: u16, stroke_q8: u16, rotation_q8: u16) -> Self {
        Self {
            icon_id,
            size_px,
            stroke_q8,
            rotation_q8,
        }
    }
}

/// Metadata for a single variable-length mask stored in a generation arena.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MaskSlot<K> {
    key: K,
    offset: usize,
    len: usize,
    generation: u32,
}

/// Outcome of [`StrokeGenCache::get_or_insert_with`].
#[derive(Debug, PartialEq, Eq)]
pub enum CacheOutcome<'s> {
    /// Found in the active (`new`) generation.
    HitNew(&'s [u8]),
    /// Found in the previous (`old`) generation and promoted into `new`.
    Promoted(&'s [u8]),
    /// Found in `old` when `new` had no room to copy; caller avoids re-rasterizing.
    HitOld(&'s [u8]),
    /// Missed in both generations and rasterized into `new`.
    Inserted(&'s [u8]),
    /// Exceeded a single generation's hard byte budget; caller must draw directly.
    OversizedBypass,
}

impl<'s> CacheOutcome<'s> {
    /// Returns the cached mask slice, or `None` if bypassed as oversized.
    #[inline]
    pub fn as_slice(&self) -> Option<&'s [u8]> {
        match *self {
            Self::HitNew(s) | Self::Promoted(s) | Self::HitOld(s) | Self::Inserted(s) => Some(s),
            Self::OversizedBypass => None,
        }
    }

    /// Returns `true` if the lookup avoided re-rasterization.
    #[inline]
    pub const fn is_hit(&self) -> bool {
        matches!(self, Self::HitNew(_) | Self::Promoted(_) | Self::HitOld(_))
    }
}

/// Cumulative counters for cache behavior inspection and testing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StrokeCacheStats {
    pub hits: u32,
    pub misses: u32,
    pub promotions: u32,
    pub rotations: u32,
    pub bypassed: u32,
}

/// Fixed-memory two-generation cache for variable-length byte masks.
///
/// Memory is strictly bounded to `buf_a.len() + buf_b.len()` plus two fixed
/// `[Option<MaskSlot<K>>; SLOTS]` tables.
pub struct StrokeGenCache<'a, K, const SLOTS: usize> {
    arenas: [&'a mut [u8]; 2],
    used: [usize; 2],
    slots: [[Option<MaskSlot<K>>; SLOTS]; 2],
    count: [usize; 2],
    new_idx: usize,
    generation: u32,
    stats: StrokeCacheStats,
}

impl<'a, K: Copy + Eq, const SLOTS: usize> StrokeGenCache<'a, K, SLOTS> {
    /// Creates a new two-generation cache backed by caller-provided byte arenas.
    pub fn new(buf_a: &'a mut [u8], buf_b: &'a mut [u8]) -> Self {
        Self {
            arenas: [buf_a, buf_b],
            used: [0, 0],
            slots: [[None; SLOTS], [None; SLOTS]],
            count: [0, 0],
            new_idx: 0,
            generation: 0,
            stats: StrokeCacheStats::default(),
        }
    }

    /// Current generation counter (wraps cleanly on `u32::MAX`).
    #[inline]
    pub const fn generation(&self) -> u32 {
        self.generation
    }

    /// Sets the generation counter directly (useful for wrap-around tests).
    #[inline]
    pub fn set_generation(&mut self, generation: u32) {
        self.generation = generation;
    }

    /// Returns cumulative cache statistics.
    #[inline]
    pub const fn stats(&self) -> StrokeCacheStats {
        self.stats
    }

    /// Total hard byte budget across both generations.
    #[inline]
    pub fn total_capacity_bytes(&self) -> usize {
        self.arenas[0].len().saturating_add(self.arenas[1].len())
    }

    /// Currently used bytes across both generations.
    #[inline]
    pub fn total_used_bytes(&self) -> usize {
        self.used[0].saturating_add(self.used[1])
    }

    /// Used bytes in the active (`new`) generation.
    #[inline]
    pub fn new_used_bytes(&self) -> usize {
        self.used[self.new_idx]
    }

    /// Hard byte capacity of the active (`new`) generation.
    #[inline]
    pub fn new_capacity_bytes(&self) -> usize {
        self.arenas[self.new_idx].len()
    }

    /// Rotates generations: drops the old generation and starts a fresh `new` generation.
    pub fn rotate(&mut self) {
        let next_idx = 1 - self.new_idx;
        self.used[next_idx] = 0;
        self.count[next_idx] = 0;
        self.slots[next_idx] = [None; SLOTS];
        self.new_idx = next_idx;
        self.generation = self.generation.wrapping_add(1);
        self.stats.rotations = self.stats.rotations.wrapping_add(1);
    }

    /// Drops all entries from both generations and resets byte usage.
    pub fn clear(&mut self) {
        self.used = [0, 0];
        self.count = [0, 0];
        self.slots = [[None; SLOTS], [None; SLOTS]];
        self.generation = self.generation.wrapping_add(1);
    }

    /// Looks up `key` or rasterizes it into the active generation.
    ///
    /// If `byte_len` exceeds the active generation arena's capacity (or `SLOTS == 0`),
    /// returns [`CacheOutcome::OversizedBypass`] without mutating the cache.
    pub fn get_or_insert_with<F>(
        &mut self,
        key: K,
        byte_len: usize,
        rasterize: F,
    ) -> CacheOutcome<'_>
    where
        F: FnOnce(&mut [u8]),
    {
        if SLOTS == 0 || byte_len > self.arenas[self.new_idx].len() {
            self.stats.bypassed = self.stats.bypassed.wrapping_add(1);
            return CacheOutcome::OversizedBypass;
        }

        let new_idx = self.new_idx;
        let old_idx = 1 - new_idx;

        if let Some(slot) = self.find_slot(new_idx, key) {
            self.stats.hits = self.stats.hits.wrapping_add(1);
            let start = slot.offset;
            let end = start + slot.len;
            return CacheOutcome::HitNew(&self.arenas[new_idx][start..end]);
        }

        if let Some(old_slot) = self.find_slot(old_idx, key) {
            self.stats.hits = self.stats.hits.wrapping_add(1);
            let old_start = old_slot.offset;
            let old_end = old_start + old_slot.len;
            let len = old_slot.len;

            if self.count[new_idx] < SLOTS
                && self.used[new_idx].saturating_add(len) <= self.arenas[new_idx].len()
            {
                let dst_start = self.used[new_idx];
                let dst_end = dst_start + len;

                // Split borrow of the two arenas without unsafe code.
                let (a0, a1) = self.arenas.split_at_mut(1);
                let (new_arena, old_arena) = if new_idx == 0 {
                    (&mut *a0[0], &*a1[0])
                } else {
                    (&mut *a1[0], &*a0[0])
                };
                new_arena[dst_start..dst_end].copy_from_slice(&old_arena[old_start..old_end]);

                self.slots[new_idx][self.count[new_idx]] = Some(MaskSlot {
                    key,
                    offset: dst_start,
                    len,
                    generation: self.generation,
                });
                self.count[new_idx] += 1;
                self.used[new_idx] = dst_end;
                self.stats.promotions = self.stats.promotions.wrapping_add(1);

                return CacheOutcome::Promoted(&self.arenas[new_idx][dst_start..dst_end]);
            }

            return CacheOutcome::HitOld(&self.arenas[old_idx][old_start..old_end]);
        }

        self.stats.misses = self.stats.misses.wrapping_add(1);

        if self.count[new_idx] >= SLOTS
            || self.used[new_idx].saturating_add(byte_len) > self.arenas[new_idx].len()
        {
            self.rotate();
        }

        let target_idx = self.new_idx;
        if byte_len > self.arenas[target_idx].len() {
            self.stats.bypassed = self.stats.bypassed.wrapping_add(1);
            return CacheOutcome::OversizedBypass;
        }

        let start = self.used[target_idx];
        let end = start + byte_len;
        rasterize(&mut self.arenas[target_idx][start..end]);

        let slot_pos = self.count[target_idx];
        self.slots[target_idx][slot_pos] = Some(MaskSlot {
            key,
            offset: start,
            len: byte_len,
            generation: self.generation,
        });
        self.count[target_idx] = slot_pos + 1;
        self.used[target_idx] = end;

        CacheOutcome::Inserted(&self.arenas[target_idx][start..end])
    }

    fn find_slot(&self, arena_idx: usize, key: K) -> Option<MaskSlot<K>> {
        let count = self.count[arena_idx];
        for slot in self.slots[arena_idx].iter().take(count).flatten() {
            if slot.key == key {
                return Some(*slot);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Simple fixed-capacity FIFO cache used solely as a baseline comparison in tests.
    struct FifoMaskCache<K, const N: usize> {
        keys: [Option<K>; N],
        next: usize,
        hits: u32,
        misses: u32,
    }

    impl<K: Copy + Eq, const N: usize> FifoMaskCache<K, N> {
        fn new() -> Self {
            Self {
                keys: [None; N],
                next: 0,
                hits: 0,
                misses: 0,
            }
        }

        fn access(&mut self, key: K) -> bool {
            if self.keys.iter().flatten().any(|k| *k == key) {
                self.hits += 1;
                return true;
            }
            self.misses += 1;
            self.keys[self.next] = Some(key);
            self.next = (self.next + 1) % N;
            false
        }
    }

    fn key(id: u32) -> StrokeMaskKey {
        StrokeMaskKey::new(id, 16, 256, 0)
    }

    #[test]
    fn oversized_mask_bypasses_and_preserves_budget() {
        let mut a = [0u8; 32];
        let mut b = [0u8; 32];
        let mut cache: StrokeGenCache<'_, StrokeMaskKey, 4> = StrokeGenCache::new(&mut a, &mut b);

        let mut called = false;
        let out = cache.get_or_insert_with(key(1), 40, |_| called = true);
        assert_eq!(out, CacheOutcome::OversizedBypass);
        assert!(!called);
        assert_eq!(cache.total_used_bytes(), 0);
        assert_eq!(cache.stats().bypassed, 1);
    }

    #[test]
    fn promotion_and_generation_wraparound() {
        let mut a = [0u8; 64];
        let mut b = [0u8; 64];
        let mut cache: StrokeGenCache<'_, StrokeMaskKey, 4> = StrokeGenCache::new(&mut a, &mut b);
        cache.set_generation(u32::MAX);

        let out = cache.get_or_insert_with(key(1), 8, |buf| buf.fill(0xAA));
        assert!(matches!(out, CacheOutcome::Inserted(_)));

        // Rotate across u32::MAX -> 0
        cache.rotate();
        assert_eq!(cache.generation(), 0);

        // Reuse promotes from old to new without re-rasterizing
        let mut rasterized = false;
        let out = cache.get_or_insert_with(key(1), 8, |_| rasterized = true);
        assert!(!rasterized);
        assert!(matches!(out, CacheOutcome::Promoted(s) if s.len() == 8 && s[0] == 0xAA));
        assert_eq!(cache.stats().promotions, 1);
        assert!(cache.total_used_bytes() <= cache.total_capacity_bytes());
    }

    #[test]
    fn workload_sequential_paging_ab_roundtrip_and_storm() {
        // Each mask is 8 bytes; each generation holds 4 masks (32 bytes).
        // Total budget = 64 bytes (8 masks), matching FifoMaskCache<_, 8>.
        let mut a = [0u8; 32];
        let mut b = [0u8; 32];
        let mut gen_cache: StrokeGenCache<'_, StrokeMaskKey, 4> =
            StrokeGenCache::new(&mut a, &mut b);
        let mut fifo: FifoMaskCache<StrokeMaskKey, 8> = FifoMaskCache::new();

        // 1. Sequential paging: 0..24 once
        for i in 0..24 {
            let k = key(i);
            let _ = gen_cache.get_or_insert_with(k, 8, |buf| buf.fill(i as u8));
            fifo.access(k);
        }
        assert!(gen_cache.total_used_bytes() <= gen_cache.total_capacity_bytes());

        // 2. A/B page round-trip: hot pages [100..104] vs [110..114]
        for _ in 0..6 {
            for i in 100..104 {
                let k = key(i);
                let _ = gen_cache.get_or_insert_with(k, 8, |buf| buf.fill(i as u8));
                fifo.access(k);
            }
            for i in 110..114 {
                let k = key(i);
                let _ = gen_cache.get_or_insert_with(k, 8, |buf| buf.fill(i as u8));
                fifo.access(k);
            }
        }
        let ab_stats = gen_cache.stats();
        assert!(ab_stats.hits > 0);
        assert!(ab_stats.misses <= fifo.misses + 8);
        assert!(gen_cache.total_used_bytes() <= gen_cache.total_capacity_bytes());

        // 3. One-shot icon storm: 40 unique icons
        for i in 200..240 {
            let k = key(i);
            let _ = gen_cache.get_or_insert_with(k, 8, |buf| buf.fill(0x55));
            fifo.access(k);
            assert!(gen_cache.total_used_bytes() <= gen_cache.total_capacity_bytes());
        }
    }
}
