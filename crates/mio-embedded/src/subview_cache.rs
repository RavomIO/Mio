//! Explicit dependency-key cache for reusable subview structural descriptions.
//!
//! Inspired by `iced::widget::Lazy`: callers declare an explicit [`DepKey`] for
//! a reusable subtree and cache its lightweight structural description (`T`),
//! **not** a rendered bitmap. Input handling and dependent layout remain the
//! caller's responsibility every frame.
//!
//! Strictly `#![no_std]`, zero-heap, and bounded by the compile-time capacity
//! `CAP`.

/// Explicit 64-bit dependency key for a cacheable subview subtree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct DepKey(pub u64);

const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

impl DepKey {
    /// Creates a dependency key from a raw 64-bit value.
    #[inline]
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    /// Computes a deterministic 64-bit FNV-1a dependency key from bytes.
    #[inline]
    pub const fn from_bytes(bytes: &[u8]) -> Self {
        let mut hash = FNV_OFFSET_BASIS;
        let mut i = 0;
        while i < bytes.len() {
            hash ^= bytes[i] as u64;
            hash = hash.wrapping_mul(FNV_PRIME);
            i += 1;
        }
        Self(hash)
    }

    /// Mixes a `u64` into this key (order-sensitive).
    #[inline]
    pub const fn mix_u64(self, value: u64) -> Self {
        let bytes = value.to_le_bytes();
        let mut hash = self.0;
        let mut i = 0;
        while i < bytes.len() {
            hash ^= bytes[i] as u64;
            hash = hash.wrapping_mul(FNV_PRIME);
            i += 1;
        }
        Self(hash)
    }

    /// Mixes an `i32` into this key (order-sensitive).
    #[inline]
    pub const fn mix_i32(self, value: i32) -> Self {
        self.mix_u64(value as u32 as u64)
    }

    /// Mixes a `bool` into this key (order-sensitive).
    #[inline]
    pub const fn mix_bool(self, value: bool) -> Self {
        self.mix_u64(value as u64)
    }

    /// Combines two dependency keys in an order-sensitive way.
    #[inline]
    pub const fn combine(self, other: Self) -> Self {
        self.mix_u64(other.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CacheEntry<T> {
    slot_id: u32,
    dep_key: DepKey,
    value: T,
    last_use: u64,
}

/// Fixed-capacity cache of subview structural descriptions keyed by
/// `(slot_id, DepKey)`.
///
/// Storage is bounded at compile time to `CAP` entries with zero heap
/// allocation. When full, the least-recently-used slot is evicted.
#[derive(Debug, Clone)]
pub struct SubviewCache<T: Copy, const CAP: usize> {
    entries: [Option<CacheEntry<T>>; CAP],
    clock: u64,
    build_count: u64,
    hit_count: u64,
    eviction_count: u64,
}

impl<T: Copy, const CAP: usize> Default for SubviewCache<T, CAP> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Copy, const CAP: usize> SubviewCache<T, CAP> {
    /// Creates an empty cache with capacity `CAP`.
    #[inline]
    pub const fn new() -> Self {
        Self {
            entries: [None; CAP],
            clock: 0,
            build_count: 0,
            hit_count: 0,
            eviction_count: 0,
        }
    }

    /// Returns the compile-time capacity.
    #[inline]
    pub const fn capacity(&self) -> usize {
        CAP
    }

    /// Returns the number of currently cached subviews.
    #[inline]
    pub fn len(&self) -> usize {
        self.entries.iter().filter(|e| e.is_some()).count()
    }

    /// Returns `true` when no subviews are cached.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Number of times a subview had to be built (cold miss, key change, or eviction).
    #[inline]
    pub const fn build_count(&self) -> u64 {
        self.build_count
    }

    /// Number of times a cached subview description was reused.
    #[inline]
    pub const fn hit_count(&self) -> u64 {
        self.hit_count
    }

    /// Number of times an entry was evicted due to capacity `CAP`.
    #[inline]
    pub const fn eviction_count(&self) -> u64 {
        self.eviction_count
    }

    /// Resets diagnostic counters without clearing cached entries.
    #[inline]
    pub fn reset_stats(&mut self) {
        self.build_count = 0;
        self.hit_count = 0;
        self.eviction_count = 0;
    }

    /// Removes a specific cached slot, if present.
    pub fn invalidate(&mut self, slot_id: u32) {
        for entry in &mut self.entries {
            if let Some(e) = entry
                && e.slot_id == slot_id
            {
                *entry = None;
                return;
            }
        }
    }

    /// Clears all cached entries (counters are preserved).
    pub fn clear(&mut self) {
        self.entries.fill(None);
    }

    /// Looks up `(slot_id, dep_key)` or rebuilds the structural description via
    /// `build`. Returns `(value, rebuilt)`.
    pub fn get_or_build<F>(&mut self, slot_id: u32, dep_key: DepKey, build: F) -> (T, bool)
    where
        F: FnOnce() -> T,
    {
        self.clock = self.clock.wrapping_add(1);
        let stamp = self.clock;

        if CAP == 0 {
            self.build_count += 1;
            return (build(), true);
        }

        // Fast path: slot already present.
        let mut empty_idx: Option<usize> = None;
        let mut lru_idx: usize = 0;
        let mut lru_stamp: u64 = u64::MAX;

        for (idx, slot) in self.entries.iter_mut().enumerate() {
            match slot {
                Some(entry) => {
                    if entry.slot_id == slot_id {
                        entry.last_use = stamp;
                        if entry.dep_key == dep_key {
                            self.hit_count += 1;
                            return (entry.value, false);
                        }
                        let value = build();
                        entry.dep_key = dep_key;
                        entry.value = value;
                        self.build_count += 1;
                        return (value, true);
                    }
                    if entry.last_use < lru_stamp {
                        lru_stamp = entry.last_use;
                        lru_idx = idx;
                    }
                }
                None => {
                    if empty_idx.is_none() {
                        empty_idx = Some(idx);
                    }
                }
            }
        }

        let value = build();
        self.build_count += 1;
        let target_idx = match empty_idx {
            Some(idx) => idx,
            None => {
                self.eviction_count += 1;
                lru_idx
            }
        };
        self.entries[target_idx] = Some(CacheEntry {
            slot_id,
            dep_key,
            value,
            last_use: stamp,
        });
        (value, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct ViewDesc {
        node_count: u16,
        checksum: u32,
    }

    const SLOT_SETTINGS: u32 = 1;
    const SLOT_SENSOR: u32 = 2;

    fn build_settings(theme_id: u32, lang_id: u32) -> ViewDesc {
        ViewDesc {
            node_count: 6,
            checksum: theme_id.wrapping_mul(31).wrapping_add(lang_id),
        }
    }

    fn build_sensor(temp_c_x10: i32) -> ViewDesc {
        ViewDesc {
            node_count: 2,
            checksum: temp_c_x10 as u32,
        }
    }

    #[test]
    fn static_settings_built_once_across_100_sensor_frames() {
        let mut cache: SubviewCache<ViewDesc, 4> = SubviewCache::new();
        let theme_id = 1u32;
        let lang_id = 0u32;

        let mut settings_builds = 0u32;
        let mut sensor_builds = 0u32;

        for frame in 0..100i32 {
            let settings_key = DepKey::new(0)
                .mix_u64(theme_id as u64)
                .mix_u64(lang_id as u64);
            let (settings, rebuilt) = cache.get_or_build(SLOT_SETTINGS, settings_key, || {
                settings_builds += 1;
                build_settings(theme_id, lang_id)
            });
            assert_eq!(settings, build_settings(theme_id, lang_id));
            assert_eq!(rebuilt, frame == 0);

            let temp = 200 + frame;
            let sensor_key = DepKey::new(0).mix_i32(temp);
            let (sensor, rebuilt) = cache.get_or_build(SLOT_SENSOR, sensor_key, || {
                sensor_builds += 1;
                build_sensor(temp)
            });
            assert_eq!(sensor, build_sensor(temp));
            assert!(rebuilt);
        }

        assert_eq!(settings_builds, 1);
        assert_eq!(sensor_builds, 100);
        assert_eq!(cache.build_count(), 101);
        assert_eq!(cache.hit_count(), 99);
        assert_eq!(cache.eviction_count(), 0);
    }

    #[test]
    fn dep_change_rebuilds_immediately_and_unrelated_change_keeps_static() {
        let mut cache: SubviewCache<ViewDesc, 4> = SubviewCache::new();
        let mut theme_id = 1u32;
        let lang_id = 0u32;

        let key = DepKey::new(0)
            .mix_u64(theme_id as u64)
            .mix_u64(lang_id as u64);
        let (v0, rebuilt0) =
            cache.get_or_build(SLOT_SETTINGS, key, || build_settings(theme_id, lang_id));
        assert!(rebuilt0);
        assert_eq!(v0, build_settings(1, 0));

        // Unrelated sensor change only updates dynamic slot.
        let (_, sensor_rebuilt) = cache.get_or_build(SLOT_SENSOR, DepKey::new(10), || {
            build_sensor(250)
        });
        assert!(sensor_rebuilt);
        let (v1, rebuilt1) =
            cache.get_or_build(SLOT_SETTINGS, key, || build_settings(theme_id, lang_id));
        assert!(!rebuilt1);
        assert_eq!(v1, v0);

        // Changing a declared dependency rebuilds immediately.
        theme_id = 2;
        let new_key = DepKey::new(0)
            .mix_u64(theme_id as u64)
            .mix_u64(lang_id as u64);
        let (v2, rebuilt2) =
            cache.get_or_build(SLOT_SETTINGS, new_key, || build_settings(theme_id, lang_id));
        assert!(rebuilt2);
        assert_eq!(v2, build_settings(2, 0));
    }

    #[test]
    fn missing_dependency_detected_against_full_rebuild_reference() {
        let mut cache: SubviewCache<ViewDesc, 2> = SubviewCache::new();
        let theme_id = 1u32;

        // Deliberately omit `lang_id` from the dependency key to verify the
        // contrast against an uncached full rebuild reference.
        let incomplete_key = DepKey::new(0).mix_u64(theme_id as u64);
        let (cached_initial, _) =
            cache.get_or_build(SLOT_SETTINGS, incomplete_key, || build_settings(theme_id, 0));
        assert_eq!(cached_initial, build_settings(1, 0));

        let new_lang = 1u32;
        let full_ref = build_settings(theme_id, new_lang);
        let (cached_stale, rebuilt) =
            cache.get_or_build(SLOT_SETTINGS, incomplete_key, || build_settings(theme_id, new_lang));
        assert!(!rebuilt);
        assert_ne!(
            cached_stale, full_ref,
            "omitting lang_id from DepKey yields stale view vs full rebuild"
        );

        // With the complete key, cached output matches full rebuild.
        let complete_key = DepKey::new(0)
            .mix_u64(theme_id as u64)
            .mix_u64(new_lang as u64);
        let (cached_fresh, rebuilt) =
            cache.get_or_build(SLOT_SETTINGS, complete_key, || build_settings(theme_id, new_lang));
        assert!(rebuilt);
        assert_eq!(cached_fresh, full_ref);
    }

    #[test]
    fn bounded_capacity_evicts_lru_and_invalidate_clears_slot() {
        let mut cache: SubviewCache<u32, 2> = SubviewCache::new();
        cache.get_or_build(1, DepKey::new(1), || 10);
        cache.get_or_build(2, DepKey::new(2), || 20);
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.eviction_count(), 0);

        // Touch slot 1 so slot 2 becomes LRU.
        let (v1, rebuilt) = cache.get_or_build(1, DepKey::new(1), || 99);
        assert_eq!(v1, 10);
        assert!(!rebuilt);

        // Inserting slot 3 evicts slot 2.
        cache.get_or_build(3, DepKey::new(3), || 30);
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.eviction_count(), 1);

        // Slot 2 must rebuild now.
        let (v2, rebuilt) = cache.get_or_build(2, DepKey::new(2), || 22);
        assert_eq!(v2, 22);
        assert!(rebuilt);

        cache.invalidate(2);
        assert_eq!(cache.len(), 1);
        cache.clear();
        assert!(cache.is_empty());
    }

    #[test]
    fn dep_key_mixing_is_deterministic_and_order_sensitive() {
        let a = DepKey::new(0).mix_u64(1).mix_u64(2);
        let b = DepKey::new(0).mix_u64(2).mix_u64(1);
        assert_ne!(a, b);
        assert_eq!(a, DepKey::new(0).mix_u64(1).mix_u64(2));
        assert_eq!(DepKey::from_bytes(b"settings"), DepKey::from_bytes(b"settings"));
        assert_ne!(DepKey::from_bytes(b"settings"), DepKey::from_bytes(b"sensor"));
    }
}
