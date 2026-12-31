//! Shared-element (Hero) transition pairing and single-layer flight state.
//!
//! Strictly `#![no_std]` and zero-heap: source/destination tags live in fixed
//! arrays and at most one temporary overlay flight is active at a time.

use crate::IRect;
use crate::motion::fixed::{FixedEasing, Q16_ONE, lerp_i32_q16};

/// Identifier pairing a source element and its destination counterpart.
pub type HeroTag = u32;

/// Default upper bound (in bytes) for the single temporary Hero overlay layer.
pub const HERO_OVERLAY_MAX_BYTES: usize = 4096;

/// Outcome of attempting to start a Hero transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeroStartResult {
    /// Source and destination matched within the cache budget; flight started.
    Started,
    /// Missing match, duplicate tag, zero duration, or cache budget exceeded;
    /// caller should perform an ordinary page cut.
    FallbackCut,
}

/// Which render pass is asking whether a Hero element should be drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeroDrawSlot {
    /// Original position on the departing page.
    Source,
    /// Target position on the arriving page.
    Destination,
    /// Single temporary overlay layer used during the flight.
    Overlay,
}

/// Snapshot of an active Hero flight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeroFlight {
    /// Paired element tag.
    pub tag: HeroTag,
    /// Starting pixel bounds.
    pub from: IRect,
    /// Target pixel bounds.
    pub to: IRect,
    /// Elapsed flight time in milliseconds.
    pub elapsed_ms: u32,
    /// Total flight duration in milliseconds.
    pub duration_ms: u32,
    /// Whether the flight has been reversed for a quick back navigation.
    pub reversed: bool,
    /// Estimated bytes reserved for the single temporary overlay layer.
    pub overlay_bytes: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HeroEntry {
    tag: HeroTag,
    bounds: IRect,
    duplicate: bool,
}

impl HeroEntry {
    const EMPTY: Self = Self {
        tag: 0,
        bounds: IRect::EMPTY,
        duplicate: false,
    };
}

/// Fixed-capacity coordinator for cross-page shared-element transitions.
///
/// Tracks source and destination entries by [`HeroTag`], enforces a single
/// temporary overlay layer bounded by `max_overlay_bytes`, and suppresses both
/// original positions while a flight is active so the object is drawn once.
#[derive(Debug, Clone)]
pub struct HeroCoordinator<const MAX_ENTRIES: usize = 16> {
    sources: [HeroEntry; MAX_ENTRIES],
    source_len: usize,
    dests: [HeroEntry; MAX_ENTRIES],
    dest_len: usize,
    max_overlay_bytes: usize,
    active: Option<HeroFlight>,
}

impl<const MAX_ENTRIES: usize> Default for HeroCoordinator<MAX_ENTRIES> {
    fn default() -> Self {
        Self::new(HERO_OVERLAY_MAX_BYTES)
    }
}

impl<const MAX_ENTRIES: usize> HeroCoordinator<MAX_ENTRIES> {
    /// Creates a new coordinator with an explicit overlay cache cap in bytes.
    #[must_use]
    pub const fn new(max_overlay_bytes: usize) -> Self {
        Self {
            sources: [HeroEntry::EMPTY; MAX_ENTRIES],
            source_len: 0,
            dests: [HeroEntry::EMPTY; MAX_ENTRIES],
            dest_len: 0,
            max_overlay_bytes,
            active: None,
        }
    }

    /// Returns the configured maximum overlay cache size in bytes.
    #[inline]
    #[must_use]
    pub const fn max_overlay_bytes(&self) -> usize {
        self.max_overlay_bytes
    }

    /// Returns the bytes reserved by the currently active overlay layer, or `0`.
    #[inline]
    #[must_use]
    pub const fn overlay_bytes_used(&self) -> usize {
        match self.active {
            Some(flight) => flight.overlay_bytes,
            None => 0,
        }
    }

    /// Clears collected source and destination registrations for a new transition.
    pub fn begin_collection(&mut self) {
        self.source_len = 0;
        self.dest_len = 0;
    }

    /// Registers a source element. Returns `false` if `tag` is already registered
    /// or the fixed table is full. A duplicate marks the tag invalid for matching.
    pub fn register_source(&mut self, tag: HeroTag, bounds: IRect) -> bool {
        Self::register_into(&mut self.sources, &mut self.source_len, tag, bounds)
    }

    /// Registers a destination element. Returns `false` if `tag` is already registered
    /// or the fixed table is full. A duplicate marks the tag invalid for matching.
    pub fn register_destination(&mut self, tag: HeroTag, bounds: IRect) -> bool {
        Self::register_into(&mut self.dests, &mut self.dest_len, tag, bounds)
    }

    fn register_into(
        table: &mut [HeroEntry; MAX_ENTRIES],
        len: &mut usize,
        tag: HeroTag,
        bounds: IRect,
    ) -> bool {
        for entry in table.iter_mut().take(*len) {
            if entry.tag == tag {
                entry.duplicate = true;
                return false;
            }
        }
        if *len >= MAX_ENTRIES {
            return false;
        }
        table[*len] = HeroEntry {
            tag,
            bounds,
            duplicate: false,
        };
        *len += 1;
        true
    }

    fn find_unique(table: &[HeroEntry; MAX_ENTRIES], len: usize, tag: HeroTag) -> Option<IRect> {
        for entry in table.iter().take(len) {
            if entry.tag == tag {
                return if entry.duplicate {
                    None
                } else {
                    Some(entry.bounds)
                };
            }
        }
        None
    }

    /// Attempts to start a single-layer Hero flight for `tag`.
    ///
    /// Falls back to [`HeroStartResult::FallbackCut`] when either side is missing,
    /// `tag` was duplicated on either page, `duration_ms == 0`, or the required
    /// temporary overlay buffer exceeds `max_overlay_bytes`.
    pub fn start_transition(
        &mut self,
        tag: HeroTag,
        duration_ms: u32,
        bytes_per_pixel: usize,
    ) -> HeroStartResult {
        if duration_ms == 0 || bytes_per_pixel == 0 {
            self.active = None;
            return HeroStartResult::FallbackCut;
        }
        let Some(from) = Self::find_unique(&self.sources, self.source_len, tag) else {
            self.active = None;
            return HeroStartResult::FallbackCut;
        };
        let Some(to) = Self::find_unique(&self.dests, self.dest_len, tag) else {
            self.active = None;
            return HeroStartResult::FallbackCut;
        };
        if from.is_empty() || to.is_empty() {
            self.active = None;
            return HeroStartResult::FallbackCut;
        }

        let from_area = (from.width() as usize).saturating_mul(from.height() as usize);
        let to_area = (to.width() as usize).saturating_mul(to.height() as usize);
        let overlay_bytes = from_area.max(to_area).saturating_mul(bytes_per_pixel);
        if overlay_bytes > self.max_overlay_bytes {
            self.active = None;
            return HeroStartResult::FallbackCut;
        }

        self.active = Some(HeroFlight {
            tag,
            from,
            to,
            elapsed_ms: 0,
            duration_ms,
            reversed: false,
            overlay_bytes,
        });
        HeroStartResult::Started
    }

    /// Reverses the active flight from its current interpolated bounds back toward
    /// the opposite endpoint (for quick back navigation). Returns `false` if no
    /// flight is active.
    pub fn reverse(&mut self) -> bool {
        let Some(current) = self.current_rect() else {
            return false;
        };
        let Some(mut flight) = self.active else {
            return false;
        };
        let target = flight.from;
        flight.from = current;
        flight.to = target;
        flight.elapsed_ms = 0;
        flight.reversed = !flight.reversed;
        self.active = Some(flight);
        true
    }

    /// Advances the active flight by `delta_ms`.
    ///
    /// Returns `true` while the flight remains active, or `false` once settled
    /// (at which point the temporary overlay is released).
    pub fn tick(&mut self, delta_ms: u32) -> bool {
        let Some(mut flight) = self.active else {
            return false;
        };
        flight.elapsed_ms = flight.elapsed_ms.saturating_add(delta_ms);
        if flight.elapsed_ms >= flight.duration_ms {
            self.active = None;
            return false;
        }
        self.active = Some(flight);
        true
    }

    /// Cancels any active flight immediately (falling back to ordinary rendering).
    pub fn cancel(&mut self) {
        self.active = None;
    }

    /// Updates the destination bounds of an active flight, or cancels the flight
    /// when `new_bounds` is `None` (target disappeared).
    pub fn update_destination(&mut self, tag: HeroTag, new_bounds: Option<IRect>) {
        let Some(mut flight) = self.active else {
            return;
        };
        if flight.tag != tag {
            return;
        }
        match new_bounds {
            Some(bounds) if !bounds.is_empty() => {
                flight.to = bounds;
                self.active = Some(flight);
            }
            _ => {
                self.active = None;
            }
        }
    }

    /// Returns `true` if a Hero flight is currently active.
    #[inline]
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.active.is_some()
    }

    /// Returns the snapshot of the active flight, if any.
    #[inline]
    #[must_use]
    pub const fn active_flight(&self) -> Option<HeroFlight> {
        self.active
    }

    /// Computes the interpolated overlay bounds for the active flight.
    #[must_use]
    pub fn current_rect(&self) -> Option<IRect> {
        let flight = self.active?;
        if flight.elapsed_ms >= flight.duration_ms || flight.duration_ms == 0 {
            return Some(flight.to);
        }
        let raw_t = ((flight.elapsed_ms as u64) * (Q16_ONE as u64)) / (flight.duration_ms as u64);
        let t = FixedEasing::EaseOut.at_signed(raw_t as u32);
        let x0 = lerp_i32_q16(flight.from.x0, flight.to.x0, t);
        let y0 = lerp_i32_q16(flight.from.y0, flight.to.y0, t);
        let w = lerp_i32_q16(flight.from.width(), flight.to.width(), t);
        let h = lerp_i32_q16(flight.from.height(), flight.to.height(), t);
        Some(IRect::new(x0, y0, w, h))
    }

    /// Reports whether `tag` should be drawn in `slot` for the current frame.
    ///
    /// While `tag` is actively flying, both `Source` and `Destination` return
    /// `false` and `Overlay` returns `true`, guaranteeing the object is rendered
    /// exactly once per frame.
    #[must_use]
    pub const fn should_draw(&self, tag: HeroTag, slot: HeroDrawSlot) -> bool {
        match self.active {
            Some(flight) if flight.tag == tag => matches!(slot, HeroDrawSlot::Overlay),
            _ => !matches!(slot, HeroDrawSlot::Overlay),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hero_suppresses_both_endpoints_while_flying_and_settles_to_destination() {
        let mut hero = HeroCoordinator::<8>::new(HERO_OVERLAY_MAX_BYTES);
        let from = IRect::new(10, 20, 24, 24);
        let to = IRect::new(80, 10, 48, 48);

        hero.begin_collection();
        assert!(hero.register_source(7, from));
        assert!(hero.register_destination(7, to));
        assert_eq!(hero.start_transition(7, 200, 1), HeroStartResult::Started);
        assert!(hero.is_active());
        assert_eq!(hero.overlay_bytes_used(), 48 * 48);

        // Drawn exactly once at any instant while active.
        assert!(!hero.should_draw(7, HeroDrawSlot::Source));
        assert!(!hero.should_draw(7, HeroDrawSlot::Destination));
        assert!(hero.should_draw(7, HeroDrawSlot::Overlay));

        // Mid-flight rect is between source and destination with interpolated size.
        hero.tick(100);
        let mid = hero.current_rect().unwrap();
        assert!(mid.x0 > from.x0 && mid.x0 < to.x0);
        assert!(mid.width() > from.width() && mid.width() < to.width());
        assert!(mid.height() > from.height() && mid.height() < to.height());

        // Settle releases overlay and matches standalone destination render.
        assert!(!hero.tick(100));
        assert!(!hero.is_active());
        assert_eq!(hero.overlay_bytes_used(), 0);
        assert!(hero.should_draw(7, HeroDrawSlot::Destination));
        assert!(!hero.should_draw(7, HeroDrawSlot::Overlay));
    }

    #[test]
    fn hero_falls_back_on_missing_duplicate_and_budget_exceeded() {
        let mut hero = HeroCoordinator::<4>::new(100);

        // Missing destination.
        hero.begin_collection();
        hero.register_source(1, IRect::new(0, 0, 8, 8));
        assert_eq!(hero.start_transition(1, 150, 1), HeroStartResult::FallbackCut);

        // Duplicate tag on source.
        hero.begin_collection();
        assert!(hero.register_source(2, IRect::new(0, 0, 8, 8)));
        assert!(!hero.register_source(2, IRect::new(10, 0, 8, 8)));
        assert!(hero.register_destination(2, IRect::new(20, 0, 8, 8)));
        assert_eq!(hero.start_transition(2, 150, 1), HeroStartResult::FallbackCut);

        // Duplicate tag on destination.
        hero.begin_collection();
        assert!(hero.register_source(3, IRect::new(0, 0, 8, 8)));
        assert!(hero.register_destination(3, IRect::new(20, 0, 8, 8)));
        assert!(!hero.register_destination(3, IRect::new(30, 0, 8, 8)));
        assert_eq!(hero.start_transition(3, 150, 1), HeroStartResult::FallbackCut);

        // Overlay cache budget exceeded (12*12*2 = 288 > 100).
        hero.begin_collection();
        assert!(hero.register_source(4, IRect::new(0, 0, 8, 8)));
        assert!(hero.register_destination(4, IRect::new(10, 10, 12, 12)));
        assert_eq!(hero.start_transition(4, 150, 2), HeroStartResult::FallbackCut);
        assert!(!hero.is_active());
    }

    #[test]
    fn hero_supports_quick_reverse_and_target_disappear() {
        let mut hero = HeroCoordinator::<4>::new(HERO_OVERLAY_MAX_BYTES);
        let from = IRect::new(0, 0, 16, 16);
        let to = IRect::new(100, 50, 32, 32);

        hero.begin_collection();
        hero.register_source(42, from);
        hero.register_destination(42, to);
        assert_eq!(hero.start_transition(42, 200, 1), HeroStartResult::Started);

        hero.tick(100);
        assert!(hero.reverse());
        let flight = hero.active_flight().unwrap();
        assert!(flight.reversed);
        assert_eq!(flight.to, from);

        // Target disappears mid-flight -> cancels cleanly so endpoints are not stuck hidden.
        hero.update_destination(42, None);
        assert!(!hero.is_active());
        assert!(hero.should_draw(42, HeroDrawSlot::Source));
        assert!(hero.should_draw(42, HeroDrawSlot::Destination));
        assert!(!hero.should_draw(42, HeroDrawSlot::Overlay));
    }
}
