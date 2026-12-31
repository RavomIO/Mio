//! Predictive scroll-snap controller for `#![no_std]`, zero-heap lists.
//!
//! Aligns fling momentum to the nearest legal item anchor up front (reducing
//! overshoot-and-reverse motion), waits for a configurable quiet window after
//! wheel bursts, interrupts immediately on touch-down, and snaps instantaneously
//! when reduced motion is enabled.

use super::Glide;

/// Anchor alignment within the scroll viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum SnapAlign {
    /// Align item start with viewport start.
    #[default]
    Start,
    /// Align item center with viewport center.
    Center,
    /// Align item end with viewport end.
    End,
}

impl SnapAlign {
    #[inline]
    const fn fraction(self) -> f32 {
        match self {
            Self::Start => 0.0,
            Self::Center => 0.5,
            Self::End => 1.0,
        }
    }
}

/// Configuration for [`ScrollSnap`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SnapConfig {
    /// Quiet period after the last wheel event before snapping (milliseconds).
    pub quiet_ms: u32,
    /// Minimum pixel distance required to start a snap animation.
    pub min_delta_px: f32,
    /// When `true`, snap immediately without gliding.
    pub reduced_motion: bool,
    /// Duration of the smooth snap glide in seconds.
    pub snap_duration_s: f32,
    /// Anchor alignment mode.
    pub align: SnapAlign,
}

impl Default for SnapConfig {
    fn default() -> Self {
        Self {
            quiet_ms: 150,
            min_delta_px: 0.5,
            reduced_motion: false,
            snap_duration_s: Glide::DEFAULT_SECONDS,
            align: SnapAlign::Start,
        }
    }
}

/// Predicts the resting scroll offset from `offset`, `velocity` (px/s), and
/// constant `deceleration` (px/s²), clamped to `[0.0, max_offset]`.
#[inline]
pub fn predict_stop_offset(offset: f32, velocity: f32, deceleration: f32, max_offset: f32) -> f32 {
    let max = max_offset.max(0.0);
    if deceleration <= 0.0 || !deceleration.is_finite() || !velocity.is_finite() {
        return offset.clamp(0.0, max);
    }
    let reach = (velocity * velocity.abs()) / (2.0 * deceleration);
    (offset + reach).clamp(0.0, max)
}

/// Returns the legal snap anchor nearest to `near`.
///
/// Always considers the start (`0.0`) and end (`max(content_extent - viewport, 0)`)
/// bounds in addition to every `(item_start, item_size)` anchor yielded by `items`,
/// ensuring partial first and last rows settle on valid bounds.
pub fn nearest_snap_anchor<I>(
    near: f32,
    viewport: f32,
    content_extent: f32,
    align: SnapAlign,
    items: I,
) -> f32
where
    I: IntoIterator<Item = (f32, f32)>,
{
    let max = (content_extent - viewport).max(0.0);
    let target = near.clamp(0.0, max);
    let part = align.fraction();

    let mut best = 0.0_f32;
    let mut best_dist = (best - target).abs();

    let end_dist = (max - target).abs();
    if end_dist < best_dist {
        best = max;
        best_dist = end_dist;
    }

    for (item_start, item_size) in items {
        let candidate = (item_start + part * (item_size - viewport)).clamp(0.0, max);
        let dist = (candidate - target).abs();
        if dist < best_dist {
            best = candidate;
            best_dist = dist;
        }
    }

    best
}

/// Stateful scroll-snap controller with zero heap allocation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollSnap {
    offset: f32,
    glide: Glide,
    active: bool,
    last_wheel_ms: Option<u32>,
    pending_wheel_snap: bool,
}

impl ScrollSnap {
    /// Creates a stationary controller at `offset`.
    #[inline]
    pub const fn new(offset: f32) -> Self {
        Self {
            offset,
            glide: Glide::at(offset),
            active: false,
            last_wheel_ms: None,
            pending_wheel_snap: false,
        }
    }

    /// Current scroll offset in pixels.
    #[inline]
    pub const fn offset(&self) -> f32 {
        self.offset
    }

    /// Returns `true` while a snap glide is currently running.
    #[inline]
    pub const fn is_snapping(&self) -> bool {
        self.active
    }

    /// Immediately interrupts any active snap glide or pending wheel snap.
    pub fn on_touch_down(&mut self) {
        self.active = false;
        self.pending_wheel_snap = false;
        self.glide = Glide::at(self.offset);
    }

    /// Applies a wheel scroll `delta` immediately and arms the quiet-period snap timer.
    pub fn on_wheel(&mut self, delta: f32, now_ms: u32, max_offset: f32) {
        let max = max_offset.max(0.0);
        self.offset = (self.offset + delta).clamp(0.0, max);
        self.glide = Glide::at(self.offset);
        self.active = false;
        self.last_wheel_ms = Some(now_ms);
        self.pending_wheel_snap = true;
    }

    /// Begins snapping on drag/fling release by predicting the stop offset from
    /// `velocity` and `deceleration` and aiming straight at the nearest legal anchor.
    ///
    /// Returns the chosen target anchor.
    pub fn on_release<I>(
        &mut self,
        velocity: f32,
        deceleration: f32,
        viewport: f32,
        content_extent: f32,
        config: &SnapConfig,
        items: I,
    ) -> f32
    where
        I: IntoIterator<Item = (f32, f32)>,
    {
        self.pending_wheel_snap = false;
        let max = (content_extent - viewport).max(0.0);
        let predicted = predict_stop_offset(self.offset, velocity, deceleration, max);
        let target = nearest_snap_anchor(predicted, viewport, content_extent, config.align, items);
        self.start_snap_to(target, config);
        target
    }

    /// Advances the controller by `dt_s` seconds at timestamp `now_ms`.
    ///
    /// If a wheel burst has been quiet for at least `config.quiet_ms`, starts
    /// snapping from the current offset to the nearest legal anchor.
    pub fn tick<I>(
        &mut self,
        now_ms: u32,
        dt_s: f32,
        viewport: f32,
        content_extent: f32,
        config: &SnapConfig,
        items: I,
    ) -> f32
    where
        I: IntoIterator<Item = (f32, f32)>,
    {
        if self.pending_wheel_snap
            && let Some(last) = self.last_wheel_ms
            && now_ms.wrapping_sub(last) >= config.quiet_ms
        {
            self.pending_wheel_snap = false;
            let target =
                nearest_snap_anchor(self.offset, viewport, content_extent, config.align, items);
            self.start_snap_to(target, config);
        }

        if self.active {
            self.offset = self.glide.step(dt_s);
            if !self.glide.is_moving() {
                self.offset = self.glide.step(config.snap_duration_s);
                self.active = false;
            }
        }

        self.offset
    }

    fn start_snap_to(&mut self, target: f32, config: &SnapConfig) {
        let delta = (target - self.offset).abs();
        if config.reduced_motion || delta < config.min_delta_px {
            self.offset = target;
            self.glide = Glide::at(target);
            self.active = false;
        } else {
            self.glide = Glide::at(self.offset);
            self.glide.set_target(target, config.snap_duration_s);
            self.active = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VARIABLE_ROWS: [(f32, f32); 5] = [
        (0.0, 40.0),
        (40.0, 60.0),
        (100.0, 30.0),
        (130.0, 80.0),
        (210.0, 50.0),
    ];
    const VIEWPORT: f32 = 100.0;
    const EXTENT: f32 = 260.0;

    #[test]
    fn fast_fling_aims_directly_at_predicted_anchor_without_reversing() {
        let mut snap = ScrollSnap::new(10.0);
        let cfg = SnapConfig::default();
        // Predict stop: 10 + 400^2 / (2 * 800) = 110 -> nearest start anchor is 100.0.
        let target = snap.on_release(400.0, 800.0, VIEWPORT, EXTENT, &cfg, VARIABLE_ROWS);
        assert_eq!(target, 100.0);
        assert!(snap.is_snapping());

        let mut prev = snap.offset();
        let mut now = 0;
        for _ in 0..20 {
            now += 16;
            let cur = snap.tick(now, 0.016, VIEWPORT, EXTENT, &cfg, VARIABLE_ROWS);
            assert!(cur >= prev - 1e-4, "must not reverse: {prev} -> {cur}");
            prev = cur;
        }
        assert!((snap.offset() - 100.0).abs() < 1e-3);
        assert!(!snap.is_snapping());
    }

    #[test]
    fn slow_drag_settles_on_nearest_variable_row() {
        let mut snap = ScrollSnap::new(38.0);
        let cfg = SnapConfig::default();
        let target = snap.on_release(10.0, 800.0, VIEWPORT, EXTENT, &cfg, VARIABLE_ROWS);
        assert_eq!(target, 40.0);
    }

    #[test]
    fn wheel_burst_waits_for_quiet_threshold() {
        let mut snap = ScrollSnap::new(0.0);
        let cfg = SnapConfig {
            quiet_ms: 150,
            ..SnapConfig::default()
        };
        let max = EXTENT - VIEWPORT;
        snap.on_wheel(18.0, 100, max);
        snap.on_wheel(10.0, 180, max); // total 28.0, timer reset to 180
        // At 280ms (100ms since last wheel), still waiting.
        let off = snap.tick(280, 0.016, VIEWPORT, EXTENT, &cfg, VARIABLE_ROWS);
        assert_eq!(off, 28.0);
        assert!(!snap.is_snapping());
        // At 330ms (150ms since last wheel), starts snapping toward 40.0.
        let off = snap.tick(330, 0.016, VIEWPORT, EXTENT, &cfg, VARIABLE_ROWS);
        assert!(snap.is_snapping() || (off - 40.0).abs() < 1e-3);
    }

    #[test]
    fn touch_down_interrupts_active_snap_immediately() {
        let mut snap = ScrollSnap::new(0.0);
        let cfg = SnapConfig::default();
        snap.on_release(400.0, 800.0, VIEWPORT, EXTENT, &cfg, VARIABLE_ROWS);
        let mid = snap.tick(16, 0.016, VIEWPORT, EXTENT, &cfg, VARIABLE_ROWS);
        assert!(snap.is_snapping());
        snap.on_touch_down();
        assert!(!snap.is_snapping());
        let after = snap.tick(32, 0.016, VIEWPORT, EXTENT, &cfg, VARIABLE_ROWS);
        assert_eq!(after, mid);
    }

    #[test]
    fn reduced_motion_aligns_immediately() {
        let mut snap = ScrollSnap::new(10.0);
        let cfg = SnapConfig {
            reduced_motion: true,
            ..SnapConfig::default()
        };
        let target = snap.on_release(400.0, 800.0, VIEWPORT, EXTENT, &cfg, VARIABLE_ROWS);
        assert_eq!(target, 100.0);
        assert_eq!(snap.offset(), 100.0);
        assert!(!snap.is_snapping());
    }

    #[test]
    fn partial_first_and_last_rows_clamp_to_legal_bounds() {
        // Past end clamps to max = 160.0.
        let end = nearest_snap_anchor(500.0, VIEWPORT, EXTENT, SnapAlign::Start, VARIABLE_ROWS);
        assert_eq!(end, 160.0);
        // Before start clamps to 0.0.
        let start = nearest_snap_anchor(-50.0, VIEWPORT, EXTENT, SnapAlign::Start, VARIABLE_ROWS);
        assert_eq!(start, 0.0);
        // Center alignment on row (130, 80) -> 130 + 0.5*(80-100) = 120.0.
        let center = nearest_snap_anchor(122.0, VIEWPORT, EXTENT, SnapAlign::Center, VARIABLE_ROWS);
        assert_eq!(center, 120.0);
    }
}
