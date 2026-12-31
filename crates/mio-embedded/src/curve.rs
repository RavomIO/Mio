//! Pre-baked fixed-point lookup tables for custom sensor mapping curves.
//!
//! Inspired by Godot's `Curve` baking model, [`CurveLut`] pre-samples a user-defined
//! transfer function into a fixed-size `[i32; N]` table so runtime lookups avoid
//! re-evaluating control points or splines. Unlike built-in time easing in
//! [`crate::motion`], `CurveLut` supports arbitrary input/output domains (including
//! reversed ranges) and optional monotonicity enforcement.
//!
//! # Out-of-bounds Policy, Endpoint Precision, and Byte Size
//!
//! - **Out-of-bounds input**: [`CurveLut::sample`] uses [`OutOfBoundsPolicy::Clamp`],
//!   pinning inputs below `input_min` to `samples[0]` and above `input_max` to
//!   `samples[N - 1]`. Use [`CurveLut::sample_with`] for [`OutOfBoundsPolicy::Wrap`].
//! - **Endpoint precision**: Knot `0` is always evaluated at exactly `input_min` and
//!   knot `N - 1` at exactly `input_max`.
//! - **Lookup table size**: [`CurveLut::byte_size`] returns `N * size_of::<i32>()`
//!   (4 bytes per sample). The full struct adds only the header metadata fields.

/// Monotonicity constraint applied during [`CurveLut::bake`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Monotonicity {
    /// Preserve sampled values as-is (after output-range clamping).
    #[default]
    None,
    /// Enforce `samples[i] >= samples[i - 1]`.
    NonDecreasing,
    /// Enforce `samples[i] <= samples[i - 1]`.
    NonIncreasing,
}

/// Strategy for inputs outside `[input_min, input_max]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum OutOfBoundsPolicy {
    /// Clamp input to `[input_min, input_max]`, returning exact endpoints.
    #[default]
    Clamp,
    /// Wrap input periodically into `[input_min, input_max)`.
    Wrap,
}

/// Error returned when baking a [`CurveLut`] with invalid parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum CurveError {
    /// Lookup table must contain at least 2 sample points (`N >= 2`).
    InvalidSampleCount,
    /// Input domain must satisfy `input_max > input_min`.
    InvalidInputRange,
}

/// Error report comparing a baked [`CurveLut`] against the reference curve function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct CurveErrorReport {
    /// Maximum absolute error `|lut(x) - ref(x)|` over all evaluated probe points.
    pub max_abs_error: i32,
    /// Mean absolute error (integer floor division) over all evaluated probe points.
    pub mean_abs_error: i32,
    /// Absolute error at `input_min`.
    pub endpoint_start_error: i32,
    /// Absolute error at `input_max`.
    pub endpoint_end_error: i32,
    /// Size of the sample array in bytes (`N * 4`).
    pub lut_bytes: usize,
}

/// Fixed-size, zero-heap, pre-baked sensor mapping lookup table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurveLut<const N: usize> {
    input_min: i32,
    input_max: i32,
    output_min: i32,
    output_max: i32,
    monotonicity: Monotonicity,
    samples: [i32; N],
}

impl<const N: usize> CurveLut<N> {
    /// Bakes a curve function `eval(x)` into an evenly spaced `N`-point lookup table.
    ///
    /// Samples are clamped to `[min(output_min, output_max), max(output_min, output_max)]`.
    /// Passing `output_min > output_max` is supported for reversed ranges.
    pub fn bake<F>(
        input_min: i32,
        input_max: i32,
        output_min: i32,
        output_max: i32,
        monotonicity: Monotonicity,
        mut eval: F,
    ) -> Result<Self, CurveError>
    where
        F: FnMut(i32) -> i32,
    {
        if N < 2 {
            return Err(CurveError::InvalidSampleCount);
        }
        if input_max <= input_min {
            return Err(CurveError::InvalidInputRange);
        }

        let lo = output_min.min(output_max);
        let hi = output_min.max(output_max);
        let span = i64::from(input_max) - i64::from(input_min);
        let last = (N - 1) as i64;
        let mut samples = [0i32; N];

        for (i, slot) in samples.iter_mut().enumerate() {
            let x = if i == 0 {
                input_min
            } else if i == N - 1 {
                input_max
            } else {
                let offset = (span * (i as i64) + last / 2) / last;
                (i64::from(input_min) + offset) as i32
            };
            *slot = eval(x).clamp(lo, hi);
        }

        match monotonicity {
            Monotonicity::None => {}
            Monotonicity::NonDecreasing => {
                for i in 1..N {
                    if samples[i] < samples[i - 1] {
                        samples[i] = samples[i - 1];
                    }
                }
            }
            Monotonicity::NonIncreasing => {
                for i in 1..N {
                    if samples[i] > samples[i - 1] {
                        samples[i] = samples[i - 1];
                    }
                }
            }
        }

        Ok(Self {
            input_min,
            input_max,
            output_min,
            output_max,
            monotonicity,
            samples,
        })
    }

    /// Evaluates the lookup table at `x` using [`OutOfBoundsPolicy::Clamp`].
    #[inline]
    pub fn sample(&self, x: i32) -> i32 {
        self.sample_with(x, OutOfBoundsPolicy::Clamp)
    }

    /// Evaluates the lookup table at `x` with an explicit out-of-bounds policy.
    pub fn sample_with(&self, x: i32, policy: OutOfBoundsPolicy) -> i32 {
        let span = i64::from(self.input_max) - i64::from(self.input_min);
        let rel = match policy {
            OutOfBoundsPolicy::Clamp => {
                if x <= self.input_min {
                    return self.samples[0];
                }
                if x >= self.input_max {
                    return self.samples[N - 1];
                }
                i64::from(x) - i64::from(self.input_min)
            }
            OutOfBoundsPolicy::Wrap => {
                let raw = i64::from(x) - i64::from(self.input_min);
                raw.rem_euclid(span)
            }
        };

        let last = (N - 1) as i64;
        let scaled = rel * last;
        let idx = (scaled / span) as usize;
        if idx >= N - 1 {
            return self.samples[N - 1];
        }
        let rem = scaled % span;
        let y0 = i64::from(self.samples[idx]);
        let y1 = i64::from(self.samples[idx + 1]);
        let interp = y0 + ((y1 - y0) * rem) / span;
        interp as i32
    }

    /// Returns the raw lookup table slice.
    #[inline]
    pub const fn samples(&self) -> &[i32; N] {
        &self.samples
    }

    /// Returns the input domain `(input_min, input_max)`.
    #[inline]
    pub const fn input_range(&self) -> (i32, i32) {
        (self.input_min, self.input_max)
    }

    /// Returns the output range `(output_min, output_max)`.
    #[inline]
    pub const fn output_range(&self) -> (i32, i32) {
        (self.output_min, self.output_max)
    }

    /// Returns the configured [`Monotonicity`] constraint.
    #[inline]
    pub const fn monotonicity(&self) -> Monotonicity {
        self.monotonicity
    }

    /// Returns the lookup table sample storage size in bytes (`N * size_of::<i32>()`).
    #[inline]
    pub const fn byte_size(&self) -> usize {
        N * core::mem::size_of::<i32>()
    }

    /// Measures approximation error against `eval` over `probe_count` evenly spaced points.
    pub fn measure_error<F>(&self, probe_count: usize, mut eval: F) -> CurveErrorReport
    where
        F: FnMut(i32) -> i32,
    {
        let lo = self.output_min.min(self.output_max);
        let hi = self.output_min.max(self.output_max);
        let count = probe_count.max(2);
        let span = i64::from(self.input_max) - i64::from(self.input_min);
        let last = (count - 1) as i64;

        let mut max_err: i64 = 0;
        let mut sum_err: i64 = 0;
        let mut start_err: i64 = 0;
        let mut end_err: i64 = 0;

        for i in 0..count {
            let x = if i == 0 {
                self.input_min
            } else if i == count - 1 {
                self.input_max
            } else {
                (i64::from(self.input_min) + (span * (i as i64) + last / 2) / last) as i32
            };
            let expected = i64::from(eval(x).clamp(lo, hi));
            let actual = i64::from(self.sample(x));
            let err = (actual - expected).abs();
            if err > max_err {
                max_err = err;
            }
            sum_err += err;
            if i == 0 {
                start_err = err;
            }
            if i == count - 1 {
                end_err = err;
            }
        }

        CurveErrorReport {
            max_abs_error: max_err as i32,
            mean_abs_error: (sum_err / count as i64) as i32,
            endpoint_start_error: start_err as i32,
            endpoint_end_error: end_err as i32,
            lut_bytes: self.byte_size(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deadzone_curve(x: i32) -> i32 {
        // Deadzone for [0, 200), linear ramp to 1000 over [200, 1000].
        if x < 200 {
            0
        } else {
            (i64::from(x - 200) * 1000 / 800) as i32
        }
    }

    fn steep_step_curve(x: i32) -> i32 {
        // Flat low, steep transition in [480, 520], flat high.
        if x <= 480 {
            100
        } else if x >= 520 {
            900
        } else {
            100 + (i64::from(x - 480) * 800 / 40) as i32
        }
    }

    fn reversed_range_curve(x: i32) -> i32 {
        // Maps [0, 1000] to [500, -500].
        500 - x
    }

    #[test]
    fn validates_parameters() {
        assert_eq!(
            CurveLut::<1>::bake(0, 100, 0, 100, Monotonicity::None, |x| x),
            Err(CurveError::InvalidSampleCount)
        );
        assert_eq!(
            CurveLut::<8>::bake(100, 100, 0, 100, Monotonicity::None, |x| x),
            Err(CurveError::InvalidInputRange)
        );
    }

    #[test]
    fn deadzone_error_decreases_with_density() {
        let low = CurveLut::<5>::bake(0, 1000, 0, 1000, Monotonicity::NonDecreasing, deadzone_curve)
            .unwrap();
        let high =
            CurveLut::<33>::bake(0, 1000, 0, 1000, Monotonicity::NonDecreasing, deadzone_curve)
                .unwrap();

        let r_low = low.measure_error(1001, deadzone_curve);
        let r_high = high.measure_error(1001, deadzone_curve);

        assert_eq!(r_low.endpoint_start_error, 0);
        assert_eq!(r_low.endpoint_end_error, 0);
        assert_eq!(r_high.endpoint_start_error, 0);
        assert_eq!(r_high.endpoint_end_error, 0);
        assert!(r_high.max_abs_error <= r_low.max_abs_error);
        assert_eq!(r_low.lut_bytes, 5 * 4);
        assert_eq!(r_high.lut_bytes, 33 * 4);
    }

    #[test]
    fn steep_transition_error_decreases_with_density() {
        let low =
            CurveLut::<9>::bake(0, 1000, 0, 1000, Monotonicity::NonDecreasing, steep_step_curve)
                .unwrap();
        let high =
            CurveLut::<65>::bake(0, 1000, 0, 1000, Monotonicity::NonDecreasing, steep_step_curve)
                .unwrap();

        let r_low = low.measure_error(1001, steep_step_curve);
        let r_high = high.measure_error(1001, steep_step_curve);

        assert_eq!(r_low.endpoint_start_error, 0);
        assert_eq!(r_low.endpoint_end_error, 0);
        assert!(r_high.max_abs_error < r_low.max_abs_error);
    }

    #[test]
    fn reversed_range_and_monotonicity() {
        let lut = CurveLut::<17>::bake(
            0,
            1000,
            500,
            -500,
            Monotonicity::NonIncreasing,
            reversed_range_curve,
        )
        .unwrap();

        let report = lut.measure_error(1001, reversed_range_curve);
        assert_eq!(report.endpoint_start_error, 0);
        assert_eq!(report.endpoint_end_error, 0);
        assert!(report.max_abs_error <= 1);
        assert_eq!(lut.sample(-10), 500);
        assert_eq!(lut.sample(1010), -500);
        assert_eq!(lut.byte_size(), 17 * 4);
    }

    #[test]
    fn wrap_policy_and_monotonic_enforcement() {
        let lut = CurveLut::<5>::bake(0, 100, 0, 100, Monotonicity::NonDecreasing, |x| {
            if x == 50 { 10 } else { x }
        })
        .unwrap();

        // Knot at 50 was forced up to at least the previous knot (25).
        assert!(lut.samples()[2] >= lut.samples()[1]);
        assert_eq!(lut.sample_with(125, OutOfBoundsPolicy::Wrap), lut.sample(25));
        assert_eq!(lut.sample_with(-1, OutOfBoundsPolicy::Clamp), lut.sample(0));
    }
}
