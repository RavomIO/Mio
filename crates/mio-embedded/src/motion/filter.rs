//! Integer Q16 low-pass filter and deadzone for stabilizing sensor indicator readings.
//!
//! Designed for `#![no_std]`, zero-heap embedded targets without floating-point hardware:
//! - Separates raw alarm values (`raw_q16`) from stabilized visual readings (`display_q16`).
//! - Uses unconditionally stable rational first-order low-pass `alpha = dt / (tau + dt)`.
//! - Defines explicit policies for first sample (snap), long gaps / stream recovery (snap),
//!   and deadzone gating (`display_changed`).

/// Configuration for [`FixedLowPassFilter`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct FilterConfig {
    /// Low-pass time constant in milliseconds (`0` disables smoothing).
    pub tau_ms: u32,
    /// Deadzone half-width in Q16 units (`0` disables deadzone).
    ///
    /// Visual reading (`display_q16`) updates only when
    /// `|filtered_q16 - display_q16| > deadzone_q16`.
    pub deadzone_q16: i32,
    /// Stream-drop / long-gap threshold in milliseconds (`0` disables snapping).
    ///
    /// When `dt_ms >= max_dt_ms`, the filter snaps immediately to the new raw sample.
    pub max_dt_ms: u32,
}

impl FilterConfig {
    /// Creates a new filter configuration.
    #[inline]
    #[must_use]
    pub const fn new(tau_ms: u32, deadzone_q16: i32, max_dt_ms: u32) -> Self {
        Self {
            tau_ms,
            deadzone_q16: if deadzone_q16 < 0 { 0 } else { deadzone_q16 },
            max_dt_ms,
        }
    }
}

/// Output of a single [`FixedLowPassFilter::update`] step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct FilteredReading {
    /// Unfiltered raw sensor sample in Q16. Use this directly for alarms and thresholds.
    pub raw_q16: i32,
    /// Low-pass filtered value in Q16 before deadzone gating.
    pub filtered_q16: i32,
    /// Stabilized visual reading in Q16 after deadzone gating.
    pub display_q16: i32,
    /// `true` if `display_q16` changed on this update.
    pub display_changed: bool,
    /// `true` if the filter snapped to `raw_q16` (first sample or `dt_ms >= max_dt_ms`).
    pub snapped: bool,
}

/// Zero-heap, pure-integer Q16 first-order low-pass filter with deadzone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FixedLowPassFilter {
    config: FilterConfig,
    filtered_q16: i32,
    display_q16: i32,
    last_time_ms: u32,
    initialized: bool,
}

impl FixedLowPassFilter {
    /// Creates an uninitialized filter with the given [`FilterConfig`].
    #[inline]
    #[must_use]
    pub const fn new(config: FilterConfig) -> Self {
        Self {
            config,
            filtered_q16: 0,
            display_q16: 0,
            last_time_ms: 0,
            initialized: false,
        }
    }

    /// Resets the filter so the next sample is treated as a first sample.
    #[inline]
    pub fn reset(&mut self) {
        self.filtered_q16 = 0;
        self.display_q16 = 0;
        self.last_time_ms = 0;
        self.initialized = false;
    }

    /// Returns whether at least one sample has been processed since creation or reset.
    #[inline]
    #[must_use]
    pub const fn is_initialized(&self) -> bool {
        self.initialized
    }

    /// Returns the current low-pass filtered value in Q16.
    #[inline]
    #[must_use]
    pub const fn filtered_q16(&self) -> i32 {
        self.filtered_q16
    }

    /// Returns the current deadzone-stabilized visual reading in Q16.
    #[inline]
    #[must_use]
    pub const fn display_q16(&self) -> i32 {
        self.display_q16
    }

    /// Feeds a new raw Q16 sensor sample sampled at `now_ms`.
    #[must_use]
    pub fn update(&mut self, raw_q16: i32, now_ms: u32) -> FilteredReading {
        if !self.initialized {
            self.filtered_q16 = raw_q16;
            self.display_q16 = raw_q16;
            self.last_time_ms = now_ms;
            self.initialized = true;
            return FilteredReading {
                raw_q16,
                filtered_q16: raw_q16,
                display_q16: raw_q16,
                display_changed: true,
                snapped: true,
            };
        }

        let dt_ms = now_ms.wrapping_sub(self.last_time_ms);
        self.last_time_ms = now_ms;

        if self.config.max_dt_ms > 0 && dt_ms >= self.config.max_dt_ms {
            let display_changed = self.display_q16 != raw_q16;
            self.filtered_q16 = raw_q16;
            self.display_q16 = raw_q16;
            return FilteredReading {
                raw_q16,
                filtered_q16: raw_q16,
                display_q16: raw_q16,
                display_changed,
                snapped: true,
            };
        }

        let new_filtered = if self.config.tau_ms == 0 {
            raw_q16
        } else {
            let alpha_num = dt_ms as i64;
            let alpha_den = self.config.tau_ms as i64 + alpha_num;
            let diff = raw_q16 as i64 - self.filtered_q16 as i64;
            let prod = diff * alpha_num;
            let half = alpha_den / 2;
            let step = if prod >= 0 {
                (prod + half) / alpha_den
            } else {
                (prod - half) / alpha_den
            };
            (self.filtered_q16 as i64 + step).clamp(i32::MIN as i64, i32::MAX as i64) as i32
        };

        self.filtered_q16 = new_filtered;

        let deadzone = if self.config.deadzone_q16 < 0 {
            0
        } else {
            self.config.deadzone_q16 as u32
        };
        let delta = new_filtered.abs_diff(self.display_q16);
        let display_changed = delta > deadzone;
        if display_changed {
            self.display_q16 = new_filtered;
        }

        FilteredReading {
            raw_q16,
            filtered_q16: new_filtered,
            display_q16: self.display_q16,
            display_changed,
            snapped: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motion::Q16_ONE_I32;

    const fn q16(v: i32) -> i32 {
        v * Q16_ONE_I32
    }

    #[test]
    fn first_sample_snaps_and_alarm_uses_raw() {
        let mut filter = FixedLowPassFilter::new(FilterConfig::new(200, q16(1), 1000));
        assert!(!filter.is_initialized());

        let r0 = filter.update(q16(50), 100);
        assert!(filter.is_initialized());
        assert!(r0.snapped);
        assert!(r0.display_changed);
        assert_eq!(r0.raw_q16, q16(50));
        assert_eq!(r0.filtered_q16, q16(50));
        assert_eq!(r0.display_q16, q16(50));

        // Alarm spike: raw crosses threshold (80) immediately even though display lags.
        let r1 = filter.update(q16(100), 120);
        assert!(!r1.snapped);
        assert_eq!(r1.raw_q16, q16(100));
        assert!(r1.raw_q16 >= q16(80));
        assert!(r1.display_q16 < q16(80));
    }

    #[test]
    fn stream_recovery_and_reset_snap() {
        let mut filter = FixedLowPassFilter::new(FilterConfig::new(200, q16(1), 500));
        let _ = filter.update(q16(10), 0);
        let r_normal = filter.update(q16(50), 50);
        assert!(!r_normal.snapped);
        assert!(r_normal.display_q16 < q16(50));

        // Long gap >= max_dt_ms snaps to new raw value.
        let r_gap = filter.update(q16(75), 600);
        assert!(r_gap.snapped);
        assert!(r_gap.display_changed);
        assert_eq!(r_gap.display_q16, q16(75));

        // Explicit reset treats next sample as first sample.
        filter.reset();
        assert!(!filter.is_initialized());
        let r_reset = filter.update(q16(20), 700);
        assert!(r_reset.snapped);
        assert!(r_reset.display_changed);
        assert_eq!(r_reset.display_q16, q16(20));
    }

    #[test]
    fn fixed_noise_reduces_updates() {
        // Alternating +/- 0.5 around 50.0 with deadzone 1.0 -> zero visual updates after init.
        let mut filter = FixedLowPassFilter::new(FilterConfig::new(150, Q16_ONE_I32, 1000));
        let _ = filter.update(q16(50), 0);
        let mut updates = 0usize;
        for i in 1..=20u32 {
            let noise = if i % 2 == 0 {
                Q16_ONE_I32 / 2
            } else {
                -(Q16_ONE_I32 / 2)
            };
            let r = filter.update(q16(50) + noise, i * 20);
            if r.display_changed {
                updates += 1;
            }
        }
        assert_eq!(updates, 0);
    }

    #[test]
    fn step_response_converges() {
        let mut filter = FixedLowPassFilter::new(FilterConfig::new(100, Q16_ONE_I32 / 4, 2000));
        let _ = filter.update(q16(0), 0);
        let mut converged_at_ms = None;
        let mut updates = 0usize;
        for i in 1..=60u32 {
            let t = i * 20;
            let r = filter.update(q16(100), t);
            if r.display_changed {
                updates += 1;
            }
            if converged_at_ms.is_none() && (r.display_q16 - q16(100)).abs() <= q16(5) {
                converged_at_ms = Some(t);
            }
        }
        assert!(updates > 0 && updates < 60);
        let t = converged_at_ms.expect("step response should settle within 95%");
        assert!(t <= 1000);
    }

    #[test]
    fn ramp_response_bounds_tracking_error() {
        let mut filter = FixedLowPassFilter::new(FilterConfig::new(60, Q16_ONE_I32 / 8, 2000));
        let _ = filter.update(q16(0), 0);
        let mut max_err_q16 = 0i32;
        for i in 1..=50u32 {
            let t = i * 20;
            let raw = q16(i as i32); // +1 unit per 20ms
            let r = filter.update(raw, t);
            let err = (r.raw_q16 - r.display_q16).abs();
            if err > max_err_q16 {
                max_err_q16 = err;
            }
        }
        // Steady-state lag for first-order filter on ramp is ~ tau * slope = 60ms * (1/20ms) = 3 units.
        assert!(max_err_q16 <= q16(4));
    }

    #[test]
    fn zero_tau_passthrough_respects_deadzone() {
        let mut filter = FixedLowPassFilter::new(FilterConfig::new(0, q16(2), 1000));
        let _ = filter.update(q16(10), 0);
        let r_small = filter.update(q16(12), 20);
        assert!(!r_small.display_changed);
        assert_eq!(r_small.filtered_q16, q16(12));
        assert_eq!(r_small.display_q16, q16(10));

        let r_large = filter.update(q16(13), 40);
        assert!(r_large.display_changed);
        assert_eq!(r_large.display_q16, q16(13));
    }
}
