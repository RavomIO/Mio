//! Fixed-capacity, `#![no_std]` thumbnail downsample cache.
//!
//! Caches downsampled copies keyed by `(id, version, width, height, format)`.
//! When a visible thumbnail changes size downward, the cache can start from the
//! smallest cached intermediate with matching `(id, version, format)` instead of
//! re-reading the full-resolution source image. If an item is not visible or
//! the fixed budget is insufficient, callers fall back to direct sampling.

use core::mem::size_of;

/// Pixel format included in [`ThumbKey`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ThumbFormat {
    /// 1 bit per pixel monochrome.
    Mono1,
    /// 16 bits per pixel RGB565.
    Rgb565,
    /// 32 bits per pixel XRGB8888.
    Xrgb8888,
}

impl ThumbFormat {
    /// Storage bytes required for `w * h` pixels in this format.
    #[inline]
    pub const fn bytes_for(self, w: u16, h: u16) -> usize {
        let pixels = (w as usize) * (h as usize);
        match self {
            Self::Mono1 => pixels.div_ceil(8),
            Self::Rgb565 => pixels * 2,
            Self::Xrgb8888 => pixels * 4,
        }
    }
}

/// Cache key combining resource identity, version, target size, and format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ThumbKey {
    pub id: u32,
    pub version: u32,
    pub width: u16,
    pub height: u16,
    pub format: ThumbFormat,
}

impl ThumbKey {
    #[inline]
    pub const fn new(id: u32, version: u32, width: u16, height: u16, format: ThumbFormat) -> Self {
        Self {
            id,
            version,
            width,
            height,
            format,
        }
    }

    #[inline]
    pub const fn pixel_count(self) -> usize {
        (self.width as usize) * (self.height as usize)
    }
}

/// Borrowed source image for thumbnail generation.
#[derive(Debug, Clone, Copy)]
pub struct SourceImage<'a> {
    pub id: u32,
    pub version: u32,
    pub width: u16,
    pub height: u16,
    pub format: ThumbFormat,
    pub pixels: &'a [u32],
}

impl<'a> SourceImage<'a> {
    #[inline]
    pub const fn new(
        id: u32,
        version: u32,
        width: u16,
        height: u16,
        format: ThumbFormat,
        pixels: &'a [u32],
    ) -> Self {
        Self {
            id,
            version,
            width,
            height,
            format,
            pixels,
        }
    }

    #[inline]
    pub const fn key(&self) -> ThumbKey {
        ThumbKey::new(self.id, self.version, self.width, self.height, self.format)
    }
}

/// Access and budget counters for benchmarking / verification.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ThumbStats {
    pub source_pixel_reads: u64,
    pub cache_pixel_reads: u64,
    pub cache_hits: u32,
    pub intermediate_hits: u32,
    pub cache_misses: u32,
    pub direct_fallbacks: u32,
    pub evictions: u32,
}

/// Metadata stored per cached thumbnail slot.
#[derive(Debug, Clone, Copy)]
struct ThumbEntry {
    key: ThumbKey,
    offset: usize,
    len: usize,
    last_used: u64,
}

/// Result of requesting a thumbnail from [`ThumbCache`].
#[derive(Debug, PartialEq, Eq)]
pub enum ThumbLookup<'a> {
    /// Served from a cached exact match or newly populated cache slot.
    Cached(&'a [u32]),
    /// Item was marked non-visible; no cache slot was allocated.
    NotVisible,
    /// Budget was insufficient to cache; sampled directly into caller buffer.
    DirectFallback { written: usize },
}

/// Fixed-capacity thumbnail cache with zero heap allocation.
///
/// `SLOTS` bounds the number of metadata entries, and `PIXEL_CAP` bounds the
/// total number of cached thumbnail pixels across all slots.
pub struct ThumbCache<const SLOTS: usize, const PIXEL_CAP: usize> {
    entries: [Option<ThumbEntry>; SLOTS],
    pixels: [u32; PIXEL_CAP],
    used_pixels: usize,
    tick: u64,
    byte_budget: usize,
}

impl<const SLOTS: usize, const PIXEL_CAP: usize> ThumbCache<SLOTS, PIXEL_CAP> {
    /// Creates a new empty cache whose reported memory usage is capped at `byte_budget`.
    pub fn new(byte_budget: usize) -> Self {
        Self {
            entries: [None; SLOTS],
            pixels: [0u32; PIXEL_CAP],
            used_pixels: 0,
            tick: 0,
            byte_budget,
        }
    }

    /// Fixed metadata bytes occupied by slot headers and cache bookkeeping.
    #[inline]
    pub const fn metadata_bytes() -> usize {
        SLOTS * size_of::<Option<ThumbEntry>>() + size_of::<usize>() * 2 + size_of::<u64>()
    }

    /// Currently occupied pixel storage in bytes (for the cached entries).
    #[inline]
    pub fn used_pixel_bytes(&self) -> usize {
        let mut total = 0usize;
        for entry in self.entries.iter().flatten() {
            total += entry.key.format.bytes_for(entry.key.width, entry.key.height);
        }
        total
    }

    /// Total accounted bytes including metadata and all cached thumbnails/intermediates.
    #[inline]
    pub fn total_bytes(&self) -> usize {
        Self::metadata_bytes() + self.used_pixel_bytes()
    }

    /// Configured byte budget.
    #[inline]
    pub const fn byte_budget(&self) -> usize {
        self.byte_budget
    }

    /// Returns the cached pixel slice for `key` if present, updating LRU order.
    pub fn get(&mut self, key: ThumbKey) -> Option<&[u32]> {
        self.tick = self.tick.wrapping_add(1);
        let tick = self.tick;
        let idx = self.entries.iter().position(|e| {
            e.is_some_and(|entry| entry.key == key)
        })?;
        let entry = self.entries[idx].as_mut()?;
        entry.last_used = tick;
        let start = entry.offset;
        let end = start + entry.len;
        Some(&self.pixels[start..end])
    }

    /// Requests a thumbnail of size `(target_w, target_h)` for `src`.
    ///
    /// - If `visible` is `false`, no cache slot is allocated.
    /// - If an exact match exists, returns it without reading `src`.
    /// - On miss, prefers the smallest cached intermediate with matching
    ///   `(id, version, format)` and dimensions `>= (target_w, target_h)`.
    /// - If the cache cannot fit the thumbnail within `PIXEL_CAP` or
    ///   `byte_budget`, samples directly from `src` into `fallback_buf`.
    pub fn get_or_sample<'a>(
        &'a mut self,
        src: &SourceImage<'_>,
        target_w: u16,
        target_h: u16,
        visible: bool,
        fallback_buf: &mut [u32],
        stats: &mut ThumbStats,
    ) -> ThumbLookup<'a> {
        if !visible {
            return ThumbLookup::NotVisible;
        }

        let target_key = ThumbKey::new(src.id, src.version, target_w, target_h, src.format);
        let needed_pixels = target_key.pixel_count();
        if needed_pixels == 0 || src.width == 0 || src.height == 0 {
            return ThumbLookup::DirectFallback { written: 0 };
        }

        self.tick = self.tick.wrapping_add(1);
        let tick = self.tick;

        // 1. Exact cache hit.
        if let Some(idx) = self
            .entries
            .iter()
            .position(|e| e.is_some_and(|entry| entry.key == target_key))
        {
            stats.cache_hits += 1;
            let entry = self.entries[idx].as_mut().unwrap();
            entry.last_used = tick;
            let (start, end) = (entry.offset, entry.offset + entry.len);
            return ThumbLookup::Cached(&self.pixels[start..end]);
        }

        stats.cache_misses += 1;

        let needed_bytes = target_key.format.bytes_for(target_w, target_h);
        if needed_pixels > PIXEL_CAP || Self::metadata_bytes() + needed_bytes > self.byte_budget {
            stats.direct_fallbacks += 1;
            let written = downsample_nearest(
                src.pixels,
                src.width,
                src.height,
                fallback_buf,
                target_w,
                target_h,
                &mut stats.source_pixel_reads,
            );
            return ThumbLookup::DirectFallback { written };
        }

        // 2. Find smallest cached intermediate with matching (id, version, format)
        //    whose dimensions are >= target dimensions.
        let intermediate = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(idx, slot)| {
                let entry = (*slot)?;
                if entry.key.id == src.id
                    && entry.key.version == src.version
                    && entry.key.format == src.format
                    && entry.key.width >= target_w
                    && entry.key.height >= target_h
                {
                    Some((idx, entry.key.pixel_count(), entry.key.width, entry.key.height))
                } else {
                    None
                }
            })
            .min_by_key(|&(_, count, _, _)| count);

        // Ensure we have a free slot and enough pixel/byte budget.
        while self.used_pixels + needed_pixels > PIXEL_CAP
            || self.total_bytes() + needed_bytes > self.byte_budget
            || self.entries.iter().all(|e| e.is_some())
        {
            let Some(evict_idx) = self.find_lru_slot(intermediate.map(|(i, _, _, _)| i)) else {
                stats.direct_fallbacks += 1;
                let written = downsample_nearest(
                    src.pixels,
                    src.width,
                    src.height,
                    fallback_buf,
                    target_w,
                    target_h,
                    &mut stats.source_pixel_reads,
                );
                return ThumbLookup::DirectFallback { written };
            };
            self.evict_slot(evict_idx);
            stats.evictions += 1;
        }

        // Sample into `fallback_buf` first so we never alias `self.pixels`.
        if fallback_buf.len() < needed_pixels {
            stats.direct_fallbacks += 1;
            let written = downsample_nearest(
                src.pixels,
                src.width,
                src.height,
                fallback_buf,
                target_w,
                target_h,
                &mut stats.source_pixel_reads,
            );
            return ThumbLookup::DirectFallback { written };
        }

        if let Some((inter_idx, _, iw, ih)) = intermediate {
            stats.intermediate_hits += 1;
            let entry = self.entries[inter_idx].unwrap();
            let inter_slice = &self.pixels[entry.offset..entry.offset + entry.len];
            downsample_nearest(
                inter_slice,
                iw,
                ih,
                &mut fallback_buf[..needed_pixels],
                target_w,
                target_h,
                &mut stats.cache_pixel_reads,
            );
            if let Some(e) = self.entries[inter_idx].as_mut() {
                e.last_used = tick;
            }
        } else {
            downsample_nearest(
                src.pixels,
                src.width,
                src.height,
                &mut fallback_buf[..needed_pixels],
                target_w,
                target_h,
                &mut stats.source_pixel_reads,
            );
        }

        let offset = self.used_pixels;
        let end = offset + needed_pixels;
        self.pixels[offset..end].copy_from_slice(&fallback_buf[..needed_pixels]);
        self.used_pixels = end;

        let slot_idx = self
            .entries
            .iter()
            .position(|e| e.is_none())
            .expect("free slot ensured above");
        self.entries[slot_idx] = Some(ThumbEntry {
            key: target_key,
            offset,
            len: needed_pixels,
            last_used: tick,
        });

        ThumbLookup::Cached(&self.pixels[offset..end])
    }

    fn find_lru_slot(&self, skip_idx: Option<usize>) -> Option<usize> {
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(idx, slot)| {
                if Some(idx) == skip_idx {
                    return None;
                }
                let entry = (*slot)?;
                Some((idx, entry.last_used))
            })
            .min_by_key(|&(_, last_used)| last_used)
            .map(|(idx, _)| idx)
    }

    fn evict_slot(&mut self, evict_idx: usize) {
        let Some(removed) = self.entries[evict_idx].take() else {
            return;
        };
        let shift = removed.len;
        let tail_start = removed.offset + shift;
        let tail_end = self.used_pixels;
        if tail_start < tail_end {
            self.pixels.copy_within(tail_start..tail_end, removed.offset);
            for entry in self.entries.iter_mut().flatten() {
                if entry.offset >= tail_start {
                    entry.offset -= shift;
                }
            }
        }
        self.used_pixels -= shift;
    }
}

/// Deterministic integer nearest-neighbor downsample, counting every read.
pub fn downsample_nearest(
    src: &[u32],
    src_w: u16,
    src_h: u16,
    dst: &mut [u32],
    dst_w: u16,
    dst_h: u16,
    reads: &mut u64,
) -> usize {
    let sw = src_w as usize;
    let sh = src_h as usize;
    let dw = dst_w as usize;
    let dh = dst_h as usize;
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
        return 0;
    }
    let count = (dw * dh).min(dst.len());
    for (i, out) in dst.iter_mut().take(count).enumerate() {
        let dx = i % dw;
        let dy = i / dw;
        let sx = (dx * sw) / dw;
        let sy = (dy * sh) / dh;
        let idx = sy * sw + sx;
        *reads += 1;
        *out = src.get(idx).copied().unwrap_or(0);
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_pattern(w: u16, h: u16, salt: u32) -> [u32; 64] {
        let mut buf = [0u32; 64];
        for y in 0..h as usize {
            for x in 0..w as usize {
                buf[y * w as usize + x] = salt ^ ((x as u32) << 8) ^ (y as u32);
            }
        }
        buf
    }

    #[test]
    fn repeated_display_reuses_cache_without_reading_source() {
        let src_buf = make_pattern(8, 8, 0x1100_0000);
        let src = SourceImage::new(1, 1, 8, 8, ThumbFormat::Rgb565, &src_buf);
        let mut cache = ThumbCache::<4, 64>::new(512);
        let mut scratch = [0u32; 64];
        let mut stats = ThumbStats::default();

        let first = match cache.get_or_sample(&src, 4, 4, true, &mut scratch, &mut stats) {
            ThumbLookup::Cached(px) => {
                let mut copy = [0u32; 16];
                copy.copy_from_slice(px);
                copy
            }
            other => panic!("expected cached, got {other:?}"),
        };
        assert_eq!(stats.cache_misses, 1);
        assert_eq!(stats.source_pixel_reads, 16);

        let second = match cache.get_or_sample(&src, 4, 4, true, &mut scratch, &mut stats) {
            ThumbLookup::Cached(px) => {
                let mut copy = [0u32; 16];
                copy.copy_from_slice(px);
                copy
            }
            other => panic!("expected cached, got {other:?}"),
        };
        assert_eq!(stats.cache_hits, 1);
        assert_eq!(stats.source_pixel_reads, 16);
        assert_eq!(first, second, "cache hit must preserve exact pixel quality");
        assert!(cache.total_bytes() <= cache.byte_budget());
    }

    #[test]
    fn rapid_resize_uses_intermediate_and_avoids_source_reads() {
        let src_buf = make_pattern(8, 8, 0x2200_0000);
        let src = SourceImage::new(7, 1, 8, 8, ThumbFormat::Rgb565, &src_buf);
        let mut cache = ThumbCache::<4, 64>::new(512);
        let mut scratch = [0u32; 64];
        let mut stats = ThumbStats::default();

        let _ = cache.get_or_sample(&src, 4, 4, true, &mut scratch, &mut stats);
        assert_eq!(stats.source_pixel_reads, 16);
        assert_eq!(stats.intermediate_hits, 0);

        let _ = cache.get_or_sample(&src, 2, 2, true, &mut scratch, &mut stats);
        assert_eq!(stats.source_pixel_reads, 16);
        assert_eq!(stats.intermediate_hits, 1);
        assert_eq!(stats.cache_pixel_reads, 4);
        assert!(cache.total_bytes() <= cache.byte_budget());
    }

    #[test]
    fn same_id_new_version_invalidates_match() {
        let v1_buf = make_pattern(8, 8, 0xAAAA_0000);
        let v2_buf = make_pattern(8, 8, 0x5555_0000);
        let src_v1 = SourceImage::new(42, 1, 8, 8, ThumbFormat::Xrgb8888, &v1_buf);
        let src_v2 = SourceImage::new(42, 2, 8, 8, ThumbFormat::Xrgb8888, &v2_buf);

        let mut cache = ThumbCache::<4, 64>::new(512);
        let mut scratch = [0u32; 64];
        let mut stats = ThumbStats::default();

        let _ = cache.get_or_sample(&src_v1, 4, 4, true, &mut scratch, &mut stats);
        let v2_px = match cache.get_or_sample(&src_v2, 4, 4, true, &mut scratch, &mut stats) {
            ThumbLookup::Cached(px) => px[0],
            other => panic!("expected cached v2, got {other:?}"),
        };
        assert_eq!(stats.cache_misses, 2);
        assert_eq!(stats.source_pixel_reads, 32);
        assert_eq!(v2_px, v2_buf[0]);
    }

    #[test]
    fn non_visible_and_over_budget_fallback_cleanly() {
        let src_buf = make_pattern(8, 8, 0x3300_0000);
        let src = SourceImage::new(9, 1, 8, 8, ThumbFormat::Xrgb8888, &src_buf);
        let mut cache = ThumbCache::<2, 8>::new(ThumbCache::<2, 8>::metadata_bytes() + 16);
        let mut scratch = [0u32; 64];
        let mut stats = ThumbStats::default();

        assert_eq!(
            cache.get_or_sample(&src, 2, 2, false, &mut scratch, &mut stats),
            ThumbLookup::NotVisible
        );
        assert_eq!(stats.source_pixel_reads, 0);

        assert_eq!(
            cache.get_or_sample(&src, 4, 4, true, &mut scratch, &mut stats),
            ThumbLookup::DirectFallback { written: 16 }
        );
        assert_eq!(stats.direct_fallbacks, 1);
        assert_eq!(stats.source_pixel_reads, 16);
        assert!(cache.total_bytes() <= cache.byte_budget());
    }
}
