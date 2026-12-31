//! `#![no_std]`, zero-heap fixed-point inertial scrolling and boundary bounce primitives.
//!
//! Uses Q16.16 pixel positions and fixed-timestep substepping so different display refresh
//! rates (e.g. 30 Hz, 60 Hz, 120 Hz, or jittery frames) converge to nearly identical stop
//! positions for the same flick gesture.

use super::fixed::Q16_ONE_I32;

const VELOCITY_SAMPLES: usize = 4;
const VELOCITY_WINDOW_MS: u32 = 100;

/// State of an [`InertialScroll`] viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ScrollState {
    /// At rest within valid scroll bounds.
    #[default]
    Idle,
    /// Actively controlled by a pointer drag.
    Dragging,
    /// Decelerating freely under friction.
    Coasting,
    /// Returning to `[0, max_scroll]` via a damped spring.
    Bouncing,
}

/// Fixed-point configuration for [`InertialScroll`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScrollConfig {
    /// Fixed physics substep duration in milliseconds (must be `>= 1`).
    pub substep_ms: u32,
    /// Multiplicative velocity decay per substep in Q16 (`0..=65536`).
    pub decay_per_step_q16: i32,
    /// Boundary spring stiffness per substep in Q16.
    pub spring_stiffness_q16: i32,
    /// Boundary spring velocity damping per substep in Q16 (`0..=65536`).
    pub spring_damping_q16: i32,
    /// Drag resistance applied outside `[0, max_scroll]` in Q16 (`0..=65536`).
    pub rubber_band_q16: i32,
    /// Maximum absolute velocity in Q16 pixels per millisecond.
    pub max_velocity_q16_per_ms: i32,
    /// Velocity magnitude below which coasting snaps to zero (Q16 px/ms).
    pub stop_velocity_q16_per_ms: i32,
    /// Overscroll distance below which bouncing snaps to the bound (Q16 px).
    pub stop_overscroll_q16: i32,
    /// Maximum `dt_ms` accepted in a single [`InertialScroll::step`] call.
    pub max_dt_ms: u32,
}

impl Default for ScrollConfig {
    fn default() -> Self {
        Self {
            substep_ms: 4,
            // ~0.985 per 4 ms -> comfortable mobile-like coasting decay.
            decay_per_step_q16: 64_553,
            // Spring pulls overscroll back cleanly within ~150-250 ms.
            spring_stiffness_q16: 1_200,
            // ~0.82 per 4 ms to suppress excessive oscillation.
            spring_damping_q16: 53_740,
            // 0.5x movement when dragging past an edge.
            rubber_band_q16: Q16_ONE_I32 / 2,
            // 4.0 px/ms == 4000 px/s.
            max_velocity_q16_per_ms: 4 * Q16_ONE_I32,
            // 0.02 px/ms == 20 px/s.
            stop_velocity_q16_per_ms: Q16_ONE_I32 / 50,
            // 0.25 px.
            stop_overscroll_q16: Q16_ONE_I32 / 4,
            // Clamp long stalls to 100 ms per frame.
            max_dt_ms: 100,
        }
    }
}

/// Fixed-size velocity estimator using integer math over recent pointer samples.
#[derive(Debug, Clone, Copy, Default)]
pub struct VelocityTracker {
    times_ms: [u32; VELOCITY_SAMPLES],
    positions_q16: [i32; VELOCITY_SAMPLES],
    len: usize,
    head: usize,
}

impl VelocityTracker {
    /// Creates an empty tracker.
    #[inline]
    pub const fn new() -> Self {
        Self {
            times_ms: [0; VELOCITY_SAMPLES],
            positions_q16: [0; VELOCITY_SAMPLES],
            len: 0,
            head: 0,
        }
    }

    /// Clears all recorded samples.
    #[inline]
    pub fn reset(&mut self) {
        self.len = 0;
        self.head = 0;
    }

    /// Appends a `(t_ms, pos_q16)` sample into the ring buffer.
    #[inline]
    pub fn push(&mut self, t_ms: u32, pos_q16: i32) {
        self.times_ms[self.head] = t_ms;
        self.positions_q16[self.head] = pos_q16;
        self.head = (self.head + 1) % VELOCITY_SAMPLES;
        if self.len < VELOCITY_SAMPLES {
            self.len += 1;
        }
    }

    /// Estimates velocity in Q16 pixels per millisecond, clamped to `[-max_abs, max_abs]`.
    pub fn velocity_q16_per_ms(&self, max_abs_q16_per_ms: i32) -> i32 {
        if self.len < 2 {
            return 0;
        }
        let newest_idx = (self.head + VELOCITY_SAMPLES - 1) % VELOCITY_SAMPLES;
        let newest_t = self.times_ms[newest_idx];
        let newest_pos = self.positions_q16[newest_idx];

        let mut chosen_dt = 0u32;
        let mut chosen_pos = newest_pos;

        // Walk backward from newest to oldest within the velocity window.
        for age in 1..self.len {
            let idx = (self.head + VELOCITY_SAMPLES - 1 - age) % VELOCITY_SAMPLES;
            let dt = newest_t.wrapping_sub(self.times_ms[idx]);
            if dt == 0 || dt > VELOCITY_WINDOW_MS {
                continue;
            }
            chosen_dt = dt;
            chosen_pos = self.positions_q16[idx];
        }

        if chosen_dt == 0 {
            return 0;
        }
        let dp = i64::from(newest_pos) - i64::from(chosen_pos);
        let vel = (dp / i64::from(chosen_dt))
            .clamp(i64::from(-max_abs_q16_per_ms), i64::from(max_abs_q16_per_ms));
        vel as i32
    }
}

/// Fixed-point inertial scroll controller with boundary bounce and content-resize handling.
#[derive(Debug, Clone, Copy)]
pub struct InertialScroll {
    pos_q16: i32,
    vel_q16_per_ms: i32,
    viewport_size_px: i32,
    content_size_px: i32,
    state: ScrollState,
    bounce_target_q16: i32,
    accum_ms: u32,
    tracker: VelocityTracker,
    config: ScrollConfig,
}

impl InertialScroll {
    /// Creates a new scroll controller using [`ScrollConfig::default`].
    #[inline]
    pub fn new(viewport_size_px: i32, content_size_px: i32) -> Self {
        Self::with_config(viewport_size_px, content_size_px, ScrollConfig::default())
    }

    /// Creates a new scroll controller with a custom [`ScrollConfig`].
    #[inline]
    pub fn with_config(
        viewport_size_px: i32,
        content_size_px: i32,
        config: ScrollConfig,
    ) -> Self {
        Self {
            pos_q16: 0,
            vel_q16_per_ms: 0,
            viewport_size_px: viewport_size_px.max(0),
            content_size_px: content_size_px.max(0),
            state: ScrollState::Idle,
            bounce_target_q16: 0,
            accum_ms: 0,
            tracker: VelocityTracker::new(),
            config,
        }
    }

    /// Maximum valid scroll offset in pixels (`0` when content fits in viewport).
    #[inline]
    pub fn max_scroll_px(&self) -> i32 {
        self.content_size_px
            .saturating_sub(self.viewport_size_px)
            .max(0)
    }

    /// Maximum valid scroll offset in Q16 pixels.
    #[inline]
    pub fn max_scroll_q16(&self) -> i32 {
        self.max_scroll_px().saturating_mul(Q16_ONE_I32)
    }

    /// Current rounded scroll position in pixels.
    #[inline]
    pub fn position_px(&self) -> i32 {
        let half = Q16_ONE_I32 / 2;
        if self.pos_q16 >= 0 {
            self.pos_q16.saturating_add(half) >> 16
        } else {
            -(((-self.pos_q16).saturating_add(half)) >> 16)
        }
    }

    /// Current scroll position in Q16 pixels.
    #[inline]
    pub const fn position_q16(&self) -> i32 {
        self.pos_q16
    }

    /// Current velocity in Q16 pixels per millisecond.
    #[inline]
    pub const fn velocity_q16_per_ms(&self) -> i32 {
        self.vel_q16_per_ms
    }

    /// Current controller state.
    #[inline]
    pub const fn state(&self) -> ScrollState {
        self.state
    }

    /// Returns `true` when coasting or bouncing requires further frames.
    #[inline]
    pub const fn is_animating(&self) -> bool {
        matches!(self.state, ScrollState::Coasting | ScrollState::Bouncing)
    }

    /// Updates viewport and content sizes without losing continuity.
    ///
    /// If content shrinks so the current position is past the new maximum, a non-dragging
    /// controller transitions to [`ScrollState::Bouncing`] (or clamps immediately when idle at 0).
    pub fn set_sizes(&mut self, viewport_size_px: i32, content_size_px: i32) {
        self.viewport_size_px = viewport_size_px.max(0);
        self.content_size_px = content_size_px.max(0);
        let max_q16 = self.max_scroll_q16();
        if self.state != ScrollState::Dragging && (self.pos_q16 < 0 || self.pos_q16 > max_q16) {
            if max_q16 == 0 && self.pos_q16.abs() <= self.config.stop_overscroll_q16 {
                self.stop();
            } else {
                self.bounce_target_q16 = self.pos_q16.clamp(0, max_q16);
                self.state = ScrollState::Bouncing;
                self.accum_ms = 0;
            }
        }
    }

    /// Immediately stops all motion and clamps position to `[0, max_scroll]`.
    pub fn stop(&mut self) {
        self.vel_q16_per_ms = 0;
        self.accum_ms = 0;
        self.pos_q16 = self.pos_q16.clamp(0, self.max_scroll_q16());
        self.state = ScrollState::Idle;
    }

    /// Begins a pointer press, interrupting any ongoing coasting or bouncing.
    pub fn press(&mut self, t_ms: u32) {
        self.vel_q16_per_ms = 0;
        self.accum_ms = 0;
        self.state = ScrollState::Dragging;
        self.tracker.reset();
        self.tracker.push(t_ms, self.pos_q16);
    }

    /// Applies a scroll delta in pixels during an active drag (positive scrolls down/forward).
    pub fn drag_by(&mut self, t_ms: u32, delta_px: i32) {
        if self.state != ScrollState::Dragging {
            self.press(t_ms);
        }
        let max_q16 = self.max_scroll_q16();
        let raw_delta_q16 = delta_px.saturating_mul(Q16_ONE_I32);
        let out_of_bounds = self.pos_q16 < 0 || self.pos_q16 > max_q16;
        let effective_delta_q16 = if out_of_bounds {
            q16_scale(raw_delta_q16, self.config.rubber_band_q16)
        } else {
            raw_delta_q16
        };
        self.pos_q16 = self.pos_q16.saturating_add(effective_delta_q16);
        self.tracker.push(t_ms, self.pos_q16);
    }

    /// Ends the current drag and transitions into coasting, bouncing, or idle.
    pub fn release(&mut self, t_ms: u32) {
        if self.state != ScrollState::Dragging {
            return;
        }
        self.tracker.push(t_ms, self.pos_q16);
        let vel = self
            .tracker
            .velocity_q16_per_ms(self.config.max_velocity_q16_per_ms);
        let max_q16 = self.max_scroll_q16();
        self.accum_ms = 0;

        if self.pos_q16 < 0 || self.pos_q16 > max_q16 {
            self.vel_q16_per_ms = vel;
            self.bounce_target_q16 = self.pos_q16.clamp(0, max_q16);
            self.state = ScrollState::Bouncing;
        } else if vel.abs() >= self.config.stop_velocity_q16_per_ms {
            self.vel_q16_per_ms = vel;
            self.state = ScrollState::Coasting;
        } else {
            self.vel_q16_per_ms = 0;
            self.state = ScrollState::Idle;
        }
    }

    /// Starts coasting directly from the current position with an explicit velocity (Q16 px/ms).
    pub fn fling(&mut self, vel_q16_per_ms: i32) {
        let clamped = vel_q16_per_ms.clamp(
            -self.config.max_velocity_q16_per_ms,
            self.config.max_velocity_q16_per_ms,
        );
        self.accum_ms = 0;
        let max_q16 = self.max_scroll_q16();
        if self.pos_q16 < 0 || self.pos_q16 > max_q16 {
            self.vel_q16_per_ms = clamped;
            self.bounce_target_q16 = self.pos_q16.clamp(0, max_q16);
            self.state = ScrollState::Bouncing;
        } else if clamped.abs() >= self.config.stop_velocity_q16_per_ms {
            self.vel_q16_per_ms = clamped;
            self.state = ScrollState::Coasting;
        } else {
            self.vel_q16_per_ms = 0;
            self.state = ScrollState::Idle;
        }
    }

    /// Advances physics by `dt_ms` (clamped to [`ScrollConfig::max_dt_ms`]) and returns
    /// the rounded scroll position in pixels.
    pub fn step(&mut self, dt_ms: u32) -> i32 {
        if !self.is_animating() {
            return self.position_px();
        }
        let substep = self.config.substep_ms.max(1);
        let clamped_dt = dt_ms.min(self.config.max_dt_ms);
        self.accum_ms = self.accum_ms.saturating_add(clamped_dt);

        while self.accum_ms >= substep && self.is_animating() {
            self.accum_ms -= substep;
            self.substep(substep as i32);
        }
        self.position_px()
    }

    fn substep(&mut self, dt_ms: i32) {
        let max_q16 = self.max_scroll_q16();
        match self.state {
            ScrollState::Coasting => {
                let disp = self.vel_q16_per_ms.saturating_mul(dt_ms);
                self.pos_q16 = self.pos_q16.saturating_add(disp);
                self.vel_q16_per_ms = q16_scale(self.vel_q16_per_ms, self.config.decay_per_step_q16);

                if self.pos_q16 < 0 || self.pos_q16 > max_q16 {
                    self.bounce_target_q16 = self.pos_q16.clamp(0, max_q16);
                    self.state = ScrollState::Bouncing;
                } else if self.vel_q16_per_ms.abs() < self.config.stop_velocity_q16_per_ms {
                    self.vel_q16_per_ms = 0;
                    self.accum_ms = 0;
                    self.state = ScrollState::Idle;
                }
            }
            ScrollState::Bouncing => {
                let target = self.bounce_target_q16.clamp(0, max_q16);
                let overscroll = self.pos_q16 - target;
                let spring_force = q16_scale(-overscroll, self.config.spring_stiffness_q16);
                self.vel_q16_per_ms = self
                    .vel_q16_per_ms
                    .saturating_add(q16_scale(spring_force, dt_ms * (Q16_ONE_I32 / 16)));
                self.vel_q16_per_ms =
                    q16_scale(self.vel_q16_per_ms, self.config.spring_damping_q16);
                let disp = self.vel_q16_per_ms.saturating_mul(dt_ms);
                self.pos_q16 = self.pos_q16.saturating_add(disp);

                let new_overscroll = (self.pos_q16 - target).abs();
                if new_overscroll <= self.config.stop_overscroll_q16
                    && self.vel_q16_per_ms.abs() <= self.config.stop_velocity_q16_per_ms
                {
                    self.pos_q16 = target;
                    self.vel_q16_per_ms = 0;
                    self.accum_ms = 0;
                    self.state = ScrollState::Idle;
                }
            }
            ScrollState::Idle | ScrollState::Dragging => {}
        }
    }
}

#[inline]
fn q16_scale(a: i32, b_q16: i32) -> i32 {
    ((i64::from(a) * i64::from(b_q16)) >> 16) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_to_rest(scroll: &mut InertialScroll, dt_ms: u32, max_steps: usize) -> usize {
        let mut steps = 0;
        while scroll.is_animating() && steps < max_steps {
            scroll.step(dt_ms);
            steps += 1;
        }
        assert!(!scroll.is_animating(), "scroll failed to settle at dt={dt_ms}");
        steps
    }

    #[test]
    fn frame_rate_independence_within_one_pixel() {
        let init_vel = Q16_ONE_I32; // 1.0 px/ms == 1000 px/s
        let mut s_30 = InertialScroll::new(100, 1000);
        let mut s_60 = InertialScroll::new(100, 1000);
        let mut s_120 = InertialScroll::new(100, 1000);

        s_30.fling(init_vel);
        s_60.fling(init_vel);
        s_120.fling(init_vel);

        run_to_rest(&mut s_30, 33, 500);
        run_to_rest(&mut s_60, 16, 500);
        run_to_rest(&mut s_120, 8, 500);

        let p30 = s_30.position_px();
        let p60 = s_60.position_px();
        let p120 = s_120.position_px();

        assert!((p30 - p60).abs() <= 1, "30Hz={p30}, 60Hz={p60}");
        assert!((p60 - p120).abs() <= 1, "60Hz={p60}, 120Hz={p120}");
        assert!((p30 - p120).abs() <= 1, "30Hz={p30}, 120Hz={p120}");
    }

    #[test]
    fn short_content_overscroll_bounces_back_to_zero() {
        let mut s = InertialScroll::new(200, 100);
        assert_eq!(s.max_scroll_px(), 0);
        s.press(0);
        s.drag_by(16, 40);
        s.release(32);
        assert_eq!(s.state(), ScrollState::Bouncing);
        run_to_rest(&mut s, 16, 500);
        assert_eq!(s.position_px(), 0);
        assert_eq!(s.state(), ScrollState::Idle);
    }

    #[test]
    fn press_interrupts_coasting_immediately() {
        let mut s = InertialScroll::new(100, 1000);
        s.fling(Q16_ONE_I32);
        s.step(32);
        assert!(s.is_animating());
        let stopped_at = s.position_px();

        s.press(40);
        assert!(!s.is_animating());
        assert_eq!(s.state(), ScrollState::Dragging);
        assert_eq!(s.velocity_q16_per_ms(), 0);
        s.step(32);
        assert_eq!(s.position_px(), stopped_at);
    }

    #[test]
    fn long_frame_is_clamped_and_settles() {
        let mut s = InertialScroll::new(100, 1000);
        s.fling(2 * Q16_ONE_I32);
        s.step(10_000); // Simulate 10s stall.
        assert!(s.position_px() <= s.max_scroll_px() + 100);
        run_to_rest(&mut s, 16, 500);
        assert_eq!(s.state(), ScrollState::Idle);
        assert!(s.position_px() >= 0 && s.position_px() <= s.max_scroll_px());
    }

    #[test]
    fn content_shrink_triggers_bounce_to_new_bound() {
        let mut s = InertialScroll::new(100, 500);
        s.fling(Q16_ONE_I32 * 2);
        run_to_rest(&mut s, 16, 500);
        assert!(s.position_px() > 100);

        s.set_sizes(100, 150); // New max_scroll is 50.
        assert_eq!(s.state(), ScrollState::Bouncing);
        run_to_rest(&mut s, 16, 500);
        assert_eq!(s.position_px(), 50);
    }

    #[test]
    fn drag_and_release_estimates_velocity() {
        let mut s = InertialScroll::new(100, 1000);
        s.press(0);
        s.drag_by(16, 16);
        s.drag_by(32, 16);
        s.release(48);
        assert_eq!(s.state(), ScrollState::Coasting);
        assert!(s.velocity_q16_per_ms() > 0);
        let pos_at_release = s.position_px();
        run_to_rest(&mut s, 16, 500);
        assert!(s.position_px() > pos_at_release);
    }
}
