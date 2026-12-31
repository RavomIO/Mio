//! Directional scroll prefetch and trailing retain window policy.
//!
//! Prepares items ahead of the viewport in the current scroll direction while
//! retaining recently exited items behind the viewport to reduce redundant work
//! on short reversals. Strictly `#![no_std]`, zero-heap, and interruptible by
//! incoming user input.
//!
//! When [`PrefetchConfig::enabled`] is `false`, all directional prefetching and
//! retention are disabled so callers fall back to visible-range-only access.

/// Scroll movement direction between consecutive frames or ticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ScrollDirection {
    /// No net scroll movement since the previous update.
    #[default]
    Stationary,
    /// Scrolling toward higher indices (e.g. down a vertical list).
    Forward,
    /// Scrolling toward lower indices (e.g. up a vertical list).
    Backward,
}

/// Configuration for directional prefetch ahead of the viewport and retention
/// behind it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct PrefetchConfig {
    /// Master switch. When `false`, restores visible-only behavior.
    pub enabled: bool,
    /// Maximum number of items to prefetch ahead of the viewport.
    pub ahead_items: usize,
    /// Maximum number of items to retain behind the viewport.
    pub behind_items: usize,
    /// Hard byte budget covering both prefetched and retained items.
    pub max_bytes: usize,
    /// Per-step time budget (in microseconds) for prefetch preparation.
    pub max_time_us: u32,
    /// Estimated memory footprint of a single cached item in bytes.
    pub item_bytes: usize,
    /// Estimated preparation time of a single prefetched item in microseconds.
    pub item_prep_us: u32,
}

impl PrefetchConfig {
    /// Disabled configuration that restores original visible-only behavior.
    pub const DISABLED: Self = Self {
        enabled: false,
        ahead_items: 0,
        behind_items: 0,
        max_bytes: 0,
        max_time_us: 0,
        item_bytes: 0,
        item_prep_us: 0,
    };

    /// Computes the maximum number of items allowed by `max_bytes`.
    #[inline]
    pub const fn max_items_by_bytes(&self) -> usize {
        if !self.enabled || self.item_bytes == 0 {
            0
        } else {
            self.max_bytes / self.item_bytes
        }
    }

    /// Computes the maximum number of items that can be prepared within
    /// `max_time_us`.
    #[inline]
    pub const fn max_items_by_time(&self) -> usize {
        if !self.enabled {
            0
        } else if let Some(n) = self.max_time_us.checked_div(self.item_prep_us) {
            n as usize
        } else {
            usize::MAX
        }
    }
}

/// Computed visible, ahead-prefetch, and behind-retain index ranges.
///
/// All ranges are half-open `[start, end)` and clamped to `total_items`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct PrefetchWindow {
    /// Active scroll direction used to compute this window.
    pub direction: ScrollDirection,
    /// First visible item index (inclusive).
    pub visible_start: usize,
    /// Last visible item index (exclusive).
    pub visible_end: usize,
    /// First ahead-prefetch item index (inclusive).
    pub ahead_start: usize,
    /// Last ahead-prefetch item index (exclusive).
    pub ahead_end: usize,
    /// First behind-retain item index (inclusive).
    pub behind_start: usize,
    /// Last behind-retain item index (exclusive).
    pub behind_end: usize,
}

impl PrefetchWindow {
    /// Returns `true` if `idx` falls inside the ahead-prefetch range.
    #[inline]
    pub const fn is_ahead(&self, idx: usize) -> bool {
        idx >= self.ahead_start && idx < self.ahead_end
    }

    /// Returns `true` if `idx` falls inside the behind-retain range.
    #[inline]
    pub const fn is_behind(&self, idx: usize) -> bool {
        idx >= self.behind_start && idx < self.behind_end
    }

    /// Returns `true` if `idx` falls inside the visible viewport range.
    #[inline]
    pub const fn is_visible(&self, idx: usize) -> bool {
        idx >= self.visible_start && idx < self.visible_end
    }

    /// Returns `true` if `idx` should be kept in the cache (ahead or behind).
    #[inline]
    pub const fn should_keep(&self, idx: usize) -> bool {
        self.is_ahead(idx) || self.is_behind(idx)
    }

    /// Number of items in the ahead-prefetch range.
    #[inline]
    pub const fn ahead_len(&self) -> usize {
        self.ahead_end.saturating_sub(self.ahead_start)
    }

    /// Number of items in the behind-retain range.
    #[inline]
    pub const fn behind_len(&self) -> usize {
        self.behind_end.saturating_sub(self.behind_start)
    }
}

/// Runtime telemetry for evaluating prefetch effectiveness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct PrefetchStats {
    /// Number of newly visible items that were not already cached.
    pub first_seen_misses: u64,
    /// Total number of newly visible item transitions observed.
    pub total_visible_seen: u64,
    /// Number of prefetched items evicted without ever becoming visible.
    pub unused_prefetches: u64,
    /// Total number of items prepared by prefetch steps.
    pub total_prefetched: u64,
    /// High-water mark of simultaneously cached (prefetched/retained) items.
    pub peak_cached_items: usize,
    /// High-water mark of estimated cached bytes (`peak_cached_items * item_bytes`).
    pub peak_bytes: usize,
    /// Number of prefetch steps interrupted by pending input.
    pub interrupted_steps: u64,
}

impl PrefetchStats {
    /// Returns the first-seen miss rate as a Q16 fixed-point ratio in `[0, 65536]`.
    #[inline]
    pub const fn first_seen_miss_rate_q16(&self) -> u32 {
        match (self.first_seen_misses * 65536).checked_div(self.total_visible_seen) {
            Some(v) => v as u32,
            None => 0,
        }
    }

    /// Returns the unused prefetch ratio as a Q16 fixed-point ratio in `[0, 65536]`.
    #[inline]
    pub const fn unused_prefetch_ratio_q16(&self) -> u32 {
        match (self.unused_prefetches * 65536).checked_div(self.total_prefetched) {
            Some(v) => v as u32,
            None => 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct CacheEntry {
    occupied: bool,
    index: usize,
    used_by_viewport: bool,
}

/// Zero-heap directional prefetch and retain planner.
///
/// Tracks only item indices and usage flags; it never stores business drafts or
/// triggers click/write side effects.
pub struct PrefetchPlanner<const MAX_CACHED: usize> {
    config: PrefetchConfig,
    direction: ScrollDirection,
    last_visible_start: usize,
    last_visible_end: usize,
    has_seen_viewport: bool,
    interrupted: bool,
    cache: [CacheEntry; MAX_CACHED],
    stats: PrefetchStats,
}

impl<const MAX_CACHED: usize> PrefetchPlanner<MAX_CACHED> {
    /// Creates a new planner with the given configuration.
    pub const fn new(config: PrefetchConfig) -> Self {
        Self {
            config,
            direction: ScrollDirection::Stationary,
            last_visible_start: 0,
            last_visible_end: 0,
            has_seen_viewport: false,
            interrupted: false,
            cache: [CacheEntry {
                occupied: false,
                index: 0,
                used_by_viewport: false,
            }; MAX_CACHED],
            stats: PrefetchStats {
                first_seen_misses: 0,
                total_visible_seen: 0,
                unused_prefetches: 0,
                total_prefetched: 0,
                peak_cached_items: 0,
                peak_bytes: 0,
                interrupted_steps: 0,
            },
        }
    }

    /// Returns the active configuration.
    #[inline]
    pub const fn config(&self) -> &PrefetchConfig {
        &self.config
    }

    /// Returns the current scroll direction.
    #[inline]
    pub const fn direction(&self) -> ScrollDirection {
        self.direction
    }

    /// Returns accumulated telemetry statistics.
    #[inline]
    pub const fn stats(&self) -> &PrefetchStats {
        &self.stats
    }

    /// Returns the number of currently cached indices.
    pub fn cached_count(&self) -> usize {
        let mut count = 0;
        for entry in &self.cache {
            if entry.occupied {
                count += 1;
            }
        }
        count
    }

    /// Returns `true` if `index` is currently prepared or retained.
    pub fn is_cached(&self, index: usize) -> bool {
        self.cache.iter().any(|e| e.occupied && e.index == index)
    }

    /// Signals that user input has arrived and the current prefetch step must
    /// yield immediately.
    #[inline]
    pub fn interrupt(&mut self) {
        self.interrupted = true;
    }

    /// Clears the interruption flag once input handling has finished.
    #[inline]
    pub fn clear_interrupt(&mut self) {
        self.interrupted = false;
    }

    /// Updates the configuration at runtime. Disabling immediately clears all
    /// cached entries and resets direction to [`ScrollDirection::Stationary`].
    pub fn set_config(&mut self, config: PrefetchConfig) {
        self.config = config;
        if !config.enabled {
            self.clear_cache();
            self.direction = ScrollDirection::Stationary;
            self.interrupted = false;
        }
    }

    /// Computes the directional prefetch and retain window for the current
    /// viewport `[visible_start, visible_end)` within `total_items`.
    ///
    /// Also updates direction, records first-seen misses for newly visible
    /// items, and evicts entries outside the newly allocated window.
    pub fn update_viewport(
        &mut self,
        visible_start: usize,
        visible_end: usize,
        total_items: usize,
    ) -> PrefetchWindow {
        let vis_start = visible_start.min(total_items);
        let vis_end = visible_end.max(vis_start).min(total_items);

        let prev_start = self.last_visible_start;
        let prev_end = self.last_visible_end;
        let had_prev = self.has_seen_viewport;

        let new_dir = if !had_prev || vis_start == prev_start {
            self.direction
        } else if vis_start > prev_start {
            ScrollDirection::Forward
        } else {
            ScrollDirection::Backward
        };

        // Record newly visible items and check whether they were already cached.
        for idx in vis_start..vis_end {
            let was_visible = had_prev && idx >= prev_start && idx < prev_end;
            if !was_visible {
                self.stats.total_visible_seen += 1;
                if let Some(entry) = self.cache.iter_mut().find(|e| e.occupied && e.index == idx) {
                    entry.used_by_viewport = true;
                } else {
                    self.stats.first_seen_misses += 1;
                }
            }
        }

        // Items that just left the viewport become trailing candidates if enabled.
        if had_prev && self.config.enabled {
            for idx in prev_start..prev_end {
                if idx < vis_start || idx >= vis_end {
                    self.insert_retained(idx);
                }
            }
        }

        self.direction = new_dir;
        self.last_visible_start = vis_start;
        self.last_visible_end = vis_end;
        self.has_seen_viewport = true;

        let window = self.compute_window(vis_start, vis_end, total_items, new_dir);

        if !self.config.enabled {
            self.clear_cache();
        } else {
            self.evict_outside(&window);
            self.record_peak_usage();
        }

        window
    }

    /// Runs a single bounded prefetch step for `window`.
    ///
    /// - Returns `0` immediately when disabled, interrupted, or when
    ///   `input_pending` is `true`.
    /// - Respects both `max_bytes` (via `MAX_CACHED` and `item_bytes`) and
    ///   `max_time_us` (via `item_prep_us`).
    /// - Calls `prepare(index)` only as a read-only preparation hook; never
    ///   emits click events or business writes.
    pub fn prefetch_step<F>(
        &mut self,
        window: &PrefetchWindow,
        input_pending: bool,
        mut prepare: F,
    ) -> usize
    where
        F: FnMut(usize),
    {
        if !self.config.enabled {
            return 0;
        }
        if input_pending || self.interrupted {
            self.interrupted = false;
            self.stats.interrupted_steps += 1;
            return 0;
        }

        let byte_cap = self.config.max_items_by_bytes().min(MAX_CACHED);
        let time_cap = self.config.max_items_by_time();
        if byte_cap == 0 || time_cap == 0 {
            return 0;
        }

        let mut prepared = 0;
        let start = window.ahead_start;
        let end = window.ahead_end;
        let len = end.saturating_sub(start);

        // Prepare closest items first along the scroll direction.
        for offset in 0..len {
            if prepared >= time_cap || self.cached_count() >= byte_cap {
                break;
            }
            let idx = match window.direction {
                ScrollDirection::Backward => end - 1 - offset,
                ScrollDirection::Forward | ScrollDirection::Stationary => start + offset,
            };
            if self.is_cached(idx) {
                continue;
            }
            if self.insert_prefetch(idx) {
                prepare(idx);
                prepared += 1;
                self.stats.total_prefetched += 1;
            }
        }

        self.record_peak_usage();
        prepared
    }

    fn compute_window(
        &self,
        vis_start: usize,
        vis_end: usize,
        total_items: usize,
        direction: ScrollDirection,
    ) -> PrefetchWindow {
        if !self.config.enabled || total_items == 0 {
            return PrefetchWindow {
                direction,
                visible_start: vis_start,
                visible_end: vis_end,
                ahead_start: vis_end,
                ahead_end: vis_end,
                behind_start: vis_start,
                behind_end: vis_start,
            };
        }

        let byte_cap = self.config.max_items_by_bytes().min(MAX_CACHED);
        let ahead_budget = self.config.ahead_items.min(byte_cap);
        let behind_budget = self.config.behind_items.min(byte_cap.saturating_sub(ahead_budget));

        let (ahead_start, ahead_end, behind_start, behind_end) = match direction {
            ScrollDirection::Forward | ScrollDirection::Stationary => (
                vis_end,
                vis_end.saturating_add(ahead_budget).min(total_items),
                vis_start.saturating_sub(behind_budget),
                vis_start,
            ),
            ScrollDirection::Backward => (
                vis_start.saturating_sub(ahead_budget),
                vis_start,
                vis_end,
                vis_end.saturating_add(behind_budget).min(total_items),
            ),
        };

        PrefetchWindow {
            direction,
            visible_start: vis_start,
            visible_end: vis_end,
            ahead_start,
            ahead_end,
            behind_start,
            behind_end,
        }
    }

    fn insert_prefetch(&mut self, index: usize) -> bool {
        if self.is_cached(index) {
            return false;
        }
        if let Some(slot) = self.cache.iter_mut().find(|e| !e.occupied) {
            *slot = CacheEntry {
                occupied: true,
                index,
                used_by_viewport: false,
            };
            true
        } else {
            false
        }
    }

    fn insert_retained(&mut self, index: usize) {
        if self.is_cached(index) {
            return;
        }
        if let Some(slot) = self.cache.iter_mut().find(|e| !e.occupied) {
            *slot = CacheEntry {
                occupied: true,
                index,
                used_by_viewport: true,
            };
        }
    }

    fn evict_outside(&mut self, window: &PrefetchWindow) {
        for entry in &mut self.cache {
            if entry.occupied && !window.should_keep(entry.index) {
                if !entry.used_by_viewport {
                    self.stats.unused_prefetches += 1;
                }
                entry.occupied = false;
                entry.index = 0;
                entry.used_by_viewport = false;
            }
        }
    }

    fn clear_cache(&mut self) {
        for entry in &mut self.cache {
            entry.occupied = false;
            entry.index = 0;
            entry.used_by_viewport = false;
        }
    }

    fn record_peak_usage(&mut self) {
        let count = self.cached_count();
        if count > self.stats.peak_cached_items {
            self.stats.peak_cached_items = count;
        }
        let bytes = count.saturating_mul(self.config.item_bytes);
        if bytes > self.stats.peak_bytes {
            self.stats.peak_bytes = bytes;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_cfg() -> PrefetchConfig {
        PrefetchConfig {
            enabled: true,
            ahead_items: 4,
            behind_items: 2,
            max_bytes: 6 * 64,
            max_time_us: 400,
            item_bytes: 64,
            item_prep_us: 100,
        }
    }

    #[test]
    fn disabled_restores_visible_only_behavior() {
        let mut planner = PrefetchPlanner::<8>::new(PrefetchConfig::DISABLED);
        let win = planner.update_viewport(10, 16, 100);
        assert_eq!(win.ahead_len(), 0);
        assert_eq!(win.behind_len(), 0);

        let mut called = 0usize;
        let prepared = planner.prefetch_step(&win, false, |_| called += 1);
        assert_eq!(prepared, 0);
        assert_eq!(called, 0);
        assert_eq!(planner.cached_count(), 0);
        assert_eq!(planner.stats().peak_bytes, 0);
    }

    #[test]
    fn steady_scroll_has_low_miss_rate_and_bounded_memory() {
        let cfg = default_cfg();
        let mut planner = PrefetchPlanner::<8>::new(cfg);
        let total = 50;
        let view_len = 6;

        let mut win = planner.update_viewport(0, view_len, total);
        planner.prefetch_step(&win, false, |_| {});

        for start in 1..20 {
            win = planner.update_viewport(start, start + view_len, total);
            planner.prefetch_step(&win, false, |_| {});
        }

        let stats = planner.stats();
        assert!(stats.first_seen_miss_rate_q16() < 65536 / 2);
        assert!(stats.peak_bytes <= cfg.max_bytes);
        assert_eq!(stats.unused_prefetches, 0);
    }

    #[test]
    fn fast_flick_respects_byte_and_time_budgets() {
        let cfg = PrefetchConfig {
            enabled: true,
            ahead_items: 6,
            behind_items: 2,
            max_bytes: 4 * 128,
            max_time_us: 250,
            item_bytes: 128,
            item_prep_us: 100,
        };
        let mut planner = PrefetchPlanner::<16>::new(cfg);
        let win = planner.update_viewport(0, 6, 100);
        assert_eq!(win.ahead_len(), 4);
        assert_eq!(win.behind_len(), 0);

        let prepared = planner.prefetch_step(&win, false, |_| {});
        assert_eq!(prepared, 2); // capped by max_time_us (250 / 100 = 2)

        // Flick far ahead: previous prefetches become unused and evicted.
        let win2 = planner.update_viewport(40, 46, 100);
        assert_eq!(planner.stats().unused_prefetches, 2);
        assert!(planner.stats().peak_bytes <= cfg.max_bytes);
        assert_eq!(win2.direction, ScrollDirection::Forward);
    }

    #[test]
    fn immediate_reversal_reallocates_budget_and_reuses_retained() {
        let cfg = default_cfg();
        let mut planner = PrefetchPlanner::<8>::new(cfg);
        let total = 50;

        let win1 = planner.update_viewport(10, 16, total);
        planner.prefetch_step(&win1, false, |_| {});
        let win2 = planner.update_viewport(12, 18, total);
        assert_eq!(win2.direction, ScrollDirection::Forward);
        assert!(planner.is_cached(10));
        assert!(planner.is_cached(11));

        // Reverse immediately back to 10..16: items 10 and 11 are retained hits.
        let misses_before = planner.stats().first_seen_misses;
        let win3 = planner.update_viewport(10, 16, total);
        assert_eq!(win3.direction, ScrollDirection::Backward);
        assert_eq!(planner.stats().first_seen_misses, misses_before);
        // Ahead window is now before visible_start (6..10).
        assert_eq!(win3.ahead_start, 6);
        assert_eq!(win3.ahead_end, 10);
        assert_eq!(win3.behind_start, 16);
        assert_eq!(win3.behind_end, 18);
    }

    #[test]
    fn input_interrupts_prefetch_without_side_effects() {
        let mut planner = PrefetchPlanner::<8>::new(default_cfg());
        let win = planner.update_viewport(0, 6, 40);

        let mut writes = 0usize;
        let n1 = planner.prefetch_step(&win, true, |_| writes += 1);
        assert_eq!(n1, 0);
        assert_eq!(writes, 0);
        assert_eq!(planner.stats().interrupted_steps, 1);

        planner.interrupt();
        let n2 = planner.prefetch_step(&win, false, |_| writes += 1);
        assert_eq!(n2, 0);
        assert_eq!(writes, 0);
        assert_eq!(planner.stats().interrupted_steps, 2);
    }

    #[test]
    fn empty_list_and_clamping_are_safe() {
        let mut planner = PrefetchPlanner::<4>::new(default_cfg());
        let empty = planner.update_viewport(0, 10, 0);
        assert_eq!(empty.visible_start, 0);
        assert_eq!(empty.visible_end, 0);
        assert_eq!(empty.ahead_len(), 0);
        assert_eq!(empty.behind_len(), 0);
        assert_eq!(planner.prefetch_step(&empty, false, |_| {}), 0);
    }
}
