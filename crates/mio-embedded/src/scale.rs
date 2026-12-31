//! Decoupled fixed-point scale mapping, tick generation, sparse label layout,
//! and threshold zones.
//!
//! Designed for `#![no_std]` and zero-heap environments. Both linear scales
//! (pixel coordinates) and circular scales (angles in degrees or decidegrees)
//! share [`ScaleMapping`] so ticks, threshold zones, and gauge needles use a
//! single source of truth.

/// Bidirectional integer mapping between a domain value range and an output
/// coordinate or angle range.
///
/// Supports negative values, reversed domain ranges (`value_min > value_max`),
/// reversed output ranges (`out_min > out_max`), and non-divisible intervals.
/// Intermediate arithmetic uses `i64` with round-half-away-from-zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ScaleMapping {
    /// Domain value mapped to `out_min`.
    pub value_min: i32,
    /// Domain value mapped to `out_max`.
    pub value_max: i32,
    /// Output value (pixel coordinate, angle, etc.) for `value_min`.
    pub out_min: i32,
    /// Output value (pixel coordinate, angle, etc.) for `value_max`.
    pub out_max: i32,
}

impl ScaleMapping {
    /// Creates a new bidirectional mapping from `[value_min, value_max]` to
    /// `[out_min, out_max]`. Either range may be reversed.
    #[inline]
    pub const fn new(value_min: i32, value_max: i32, out_min: i32, out_max: i32) -> Self {
        Self {
            value_min,
            value_max,
            out_min,
            out_max,
        }
    }

    /// Clamps `value` into the closed domain interval regardless of range direction.
    #[inline]
    pub const fn clamp_value(self, value: i32) -> i32 {
        let (lo, hi) = if self.value_min <= self.value_max {
            (self.value_min, self.value_max)
        } else {
            (self.value_max, self.value_min)
        };
        if value < lo {
            lo
        } else if value > hi {
            hi
        } else {
            value
        }
    }

    /// Clamps `out` into the closed output interval regardless of range direction.
    #[inline]
    pub const fn clamp_output(self, out: i32) -> i32 {
        let (lo, hi) = if self.out_min <= self.out_max {
            (self.out_min, self.out_max)
        } else {
            (self.out_max, self.out_min)
        };
        if out < lo {
            lo
        } else if out > hi {
            hi
        } else {
            out
        }
    }

    /// Maps a domain `value` (clamped to the domain range) to the output range.
    #[inline]
    pub const fn value_to_output(self, value: i32) -> i32 {
        let v = self.clamp_value(value);
        lerp_i32_rounded(v, self.value_min, self.value_max, self.out_min, self.out_max)
    }

    /// Maps an output coordinate or angle (clamped to the output range) back to
    /// the domain value range.
    #[inline]
    pub const fn output_to_value(self, out: i32) -> i32 {
        let o = self.clamp_output(out);
        lerp_i32_rounded(o, self.out_min, self.out_max, self.value_min, self.value_max)
    }

    /// Converts a domain `value` to a rounded pixel point on a circle centered
    /// at `(cx, cy)` with `radius`, interpreting the output range as angles in
    /// degrees (standard screen coordinates: 0° = right, 90° = down).
    #[inline]
    pub fn value_to_point_deg(self, value: i32, cx: i32, cy: i32, radius: i32) -> (i32, i32) {
        let deg = self.value_to_output(value) as f32;
        angle_deg_to_point(deg, cx, cy, radius)
    }

    /// Converts a domain `value` to a rounded pixel point on a circle centered
    /// at `(cx, cy)` with `radius`, interpreting the output range as angles in
    /// decidegrees (tenths of a degree, e.g. `1500` = `150.0°`).
    #[inline]
    pub fn value_to_point_ddeg(self, value: i32, cx: i32, cy: i32, radius: i32) -> (i32, i32) {
        let deg = self.value_to_output(value) as f32 * 0.1;
        angle_deg_to_point(deg, cx, cy, radius)
    }

    /// Returns an iterator over major and minor ticks covering `[value_min, value_max]`.
    ///
    /// - `major_step`: domain spacing between consecutive major ticks (`<= 0` emits endpoints only).
    /// - `minor_per_major`: number of minor ticks inserted strictly between adjacent major ticks.
    #[inline]
    pub const fn ticks(self, major_step: i32, minor_per_major: u16) -> ScaleTickIter {
        let dir = if self.value_min <= self.value_max { 1 } else { -1 };
        let step_mag = if major_step == i32::MIN {
            i32::MAX as i64
        } else {
            (major_step as i64).abs()
        };
        ScaleTickIter {
            mapping: self,
            dir,
            step_mag,
            minor_per_major,
            cur_major: self.value_min,
            minor_idx: 0,
            finished: false,
        }
    }
}

/// Converts an angle in degrees to a rounded integer pixel coordinate.
#[inline]
pub fn angle_deg_to_point(deg: f32, cx: i32, cy: i32, radius: i32) -> (i32, i32) {
    let rad = deg * (core::f32::consts::PI / 180.0);
    let r = radius as f32;
    let x = cx as f32 + r * libm::cosf(rad);
    let y = cy as f32 + r * libm::sinf(rad);
    (libm::roundf(x) as i32, libm::roundf(y) as i32)
}

/// Computes `out0 + (x - in0) * (out1 - out0) / (in1 - in0)` using `i64`
/// arithmetic with round-half-away-from-zero.
#[inline]
const fn lerp_i32_rounded(x: i32, in0: i32, in1: i32, out0: i32, out1: i32) -> i32 {
    let in_span = in1 as i64 - in0 as i64;
    if in_span == 0 {
        return out0;
    }
    let out_span = out1 as i64 - out0 as i64;
    let dx = x as i64 - in0 as i64;
    // Normalize denominator to positive for deterministic rounding.
    let (num, den) = if in_span > 0 {
        (dx * out_span, in_span)
    } else {
        (-(dx * out_span), -in_span)
    };
    let half = den / 2;
    let rounded = if num >= 0 {
        (num + half) / den
    } else {
        (num - half) / den
    };
    let res = out0 as i64 + rounded;
    if res > i32::MAX as i64 {
        i32::MAX
    } else if res < i32::MIN as i64 {
        i32::MIN
    } else {
        res as i32
    }
}

/// Classification of a generated scale tick mark.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum TickKind {
    /// Primary tick (eligible for labels).
    Major,
    /// Secondary subdivision tick between adjacent major ticks.
    Minor,
}

/// A single tick mark with both its domain value and mapped output position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ScaleTick {
    pub value: i32,
    pub position: i32,
    pub kind: TickKind,
}

/// Zero-allocation iterator producing major and minor [`ScaleTick`] values.
#[derive(Debug, Clone, Copy)]
pub struct ScaleTickIter {
    mapping: ScaleMapping,
    dir: i64,
    step_mag: i64,
    minor_per_major: u16,
    cur_major: i32,
    minor_idx: u16,
    finished: bool,
}

impl Iterator for ScaleTickIter {
    type Item = ScaleTick;

    fn next(&mut self) -> Option<Self::Item> {
        if self.finished {
            return None;
        }
        let end = self.mapping.value_max;
        let cur = self.cur_major;

        if self.minor_idx == 0 {
            let tick = ScaleTick {
                value: cur,
                position: self.mapping.value_to_output(cur),
                kind: TickKind::Major,
            };
            if cur == end {
                self.finished = true;
                return Some(tick);
            }
            if self.step_mag == 0 {
                self.cur_major = end;
                return Some(tick);
            }
            if self.minor_per_major > 0 {
                self.minor_idx = 1;
            } else {
                self.cur_major = self.next_major(cur, end);
            }
            return Some(tick);
        }

        let next_major = self.next_major(cur, end);
        let divs = self.minor_per_major as i64 + 1;
        let k = self.minor_idx as i64;
        let span = next_major as i64 - cur as i64;
        let num = span * k;
        let half = divs / 2;
        let delta = if num >= 0 {
            (num + half) / divs
        } else {
            (num - half) / divs
        };
        let minor_val = (cur as i64 + delta) as i32;

        if self.minor_idx >= self.minor_per_major {
            self.minor_idx = 0;
            self.cur_major = next_major;
        } else {
            self.minor_idx += 1;
        }

        Some(ScaleTick {
            value: minor_val,
            position: self.mapping.value_to_output(minor_val),
            kind: TickKind::Minor,
        })
    }
}

impl ScaleTickIter {
    #[inline]
    fn next_major(&self, cur: i32, end: i32) -> i32 {
        let candidate = cur as i64 + self.dir * self.step_mag;
        if self.dir > 0 {
            candidate.min(end as i64) as i32
        } else {
            candidate.max(end as i64) as i32
        }
    }
}

/// A threshold/alert zone defined in domain value units with arbitrary style `T`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ScaleZone<T> {
    pub start: i32,
    pub end: i32,
    pub style: T,
}

impl<T> ScaleZone<T> {
    /// Creates a new threshold zone spanning `[start, end]`.
    #[inline]
    pub const fn new(start: i32, end: i32, style: T) -> Self {
        Self { start, end, style }
    }

    /// Returns the ordered domain bounds `(lo, hi)`.
    #[inline]
    pub const fn bounds(&self) -> (i32, i32) {
        if self.start <= self.end {
            (self.start, self.end)
        } else {
            (self.end, self.start)
        }
    }

    /// Maps this zone's endpoints through `mapping`, returning ordered `(out_lo, out_hi)`.
    #[inline]
    pub const fn mapped_span(&self, mapping: ScaleMapping) -> (i32, i32) {
        let a = mapping.value_to_output(self.start);
        let b = mapping.value_to_output(self.end);
        if a <= b { (a, b) } else { (b, a) }
    }
}

/// Finds the active zone index for `value`.
///
/// Adjacent zones sharing an endpoint `e` (e.g. `[0, 60]` and `[60, 100]`)
/// resolve deterministically: `e` belongs to the later zone whose lower bound
/// is `e`. The upper endpoint of a zone is matched when no other zone starts
/// at that value (or it is the last matching zone in slice order).
pub fn find_zone<T>(zones: &[ScaleZone<T>], value: i32) -> Option<usize> {
    let mut matched = None;
    for (i, zone) in zones.iter().enumerate() {
        let (lo, hi) = zone.bounds();
        if value >= lo && value < hi {
            return Some(i);
        }
        if value == hi {
            matched = Some(i);
        }
    }
    matched
}

/// Tracks previously placed labels so narrow screens never draw overlapping
/// scale labels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SparseLabelFilter {
    min_gap: i32,
    prev_right: Option<i32>,
}

impl SparseLabelFilter {
    /// Creates a new filter enforcing at least `min_gap` pixels between adjacent labels.
    #[inline]
    pub const fn new(min_gap: i32) -> Self {
        Self {
            min_gap: if min_gap < 0 { 0 } else { min_gap },
            prev_right: None,
        }
    }

    /// Returns `true` and records `[left, right]` if a label centered at `center`
    /// with pixel width `width` does not overlap the previously accepted label.
    #[inline]
    pub fn accept(&mut self, center: i32, width: i32) -> bool {
        let w = width.max(0);
        let left = center - w / 2;
        let right = left + w;
        if let Some(prev) = self.prev_right
            && left < prev + self.min_gap
        {
            return false;
        }
        self.prev_right = Some(right);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forward_negative_and_roundtrip() {
        let m = ScaleMapping::new(-40, 120, 0, 160);
        assert_eq!(m.value_to_output(-40), 0);
        assert_eq!(m.value_to_output(0), 40);
        assert_eq!(m.value_to_output(120), 160);
        assert_eq!(m.value_to_output(-100), 0);
        assert_eq!(m.value_to_output(200), 160);

        for v in (-40..=120).step_by(5) {
            let out = m.value_to_output(v);
            assert_eq!(m.output_to_value(out), v);
        }
    }

    #[test]
    fn reversed_domain_and_output_ranges() {
        let rev_domain = ScaleMapping::new(100, 0, 0, 200);
        assert_eq!(rev_domain.value_to_output(100), 0);
        assert_eq!(rev_domain.value_to_output(50), 100);
        assert_eq!(rev_domain.value_to_output(0), 200);
        assert_eq!(rev_domain.output_to_value(100), 50);

        let rev_out = ScaleMapping::new(-50, 50, 100, 0);
        assert_eq!(rev_out.value_to_output(-50), 100);
        assert_eq!(rev_out.value_to_output(0), 50);
        assert_eq!(rev_out.value_to_output(50), 0);
        assert_eq!(rev_out.output_to_value(25), 25);
    }

    #[test]
    fn non_divisible_intervals_and_ticks() {
        let m = ScaleMapping::new(0, 10, 0, 100);
        let ticks: [ScaleTick; 4] = {
            let mut it = m.ticks(4, 0);
            [
                it.next().unwrap(),
                it.next().unwrap(),
                it.next().unwrap(),
                it.next().unwrap(),
            ]
        };
        assert_eq!(ticks[0].value, 0);
        assert_eq!(ticks[1].value, 4);
        assert_eq!(ticks[2].value, 8);
        assert_eq!(ticks[3].value, 10);
        assert!(ticks.iter().all(|t| t.kind == TickKind::Major));

        // Verify minor ticks between reversed non-divisible endpoints.
        let rm = ScaleMapping::new(10, -5, 1500, 3900);
        let mut iter = rm.ticks(6, 1);
        let first = iter.next().unwrap();
        assert_eq!((first.value, first.kind), (10, TickKind::Major));
        let minor = iter.next().unwrap();
        assert_eq!((minor.value, minor.kind), (7, TickKind::Minor));
        let last = iter.last().unwrap();
        assert_eq!((last.value, last.kind), (-5, TickKind::Major));
    }

    #[test]
    fn adjacent_zone_boundaries() {
        let zones = [
            ScaleZone::new(0, 60, "ok"),
            ScaleZone::new(60, 85, "warn"),
            ScaleZone::new(85, 100, "crit"),
        ];
        assert_eq!(find_zone(&zones, 0), Some(0));
        assert_eq!(find_zone(&zones, 59), Some(0));
        assert_eq!(find_zone(&zones, 60), Some(1));
        assert_eq!(find_zone(&zones, 84), Some(1));
        assert_eq!(find_zone(&zones, 85), Some(2));
        assert_eq!(find_zone(&zones, 100), Some(2));
        assert_eq!(find_zone(&zones, 101), None);
    }

    #[test]
    fn threshold_tick_and_needle_align_within_one_pixel() {
        let m = ScaleMapping::new(0, 100, 1500, 3900); // 150°..390° in decidegrees
        let threshold = 75;
        let tick_pt = m.value_to_point_ddeg(threshold, 64, 64, 50);
        let needle_pt = m.value_to_point_ddeg(threshold, 64, 64, 50);
        assert!((tick_pt.0 - needle_pt.0).abs() <= 1);
        assert!((tick_pt.1 - needle_pt.1).abs() <= 1);

        // Even comparing decidegree mapping vs degree mapping stays within 1px.
        let deg_m = ScaleMapping::new(0, 100, 150, 390);
        let deg_pt = deg_m.value_to_point_deg(threshold, 64, 64, 50);
        assert!((tick_pt.0 - deg_pt.0).abs() <= 1);
        assert!((tick_pt.1 - deg_pt.1).abs() <= 1);
    }

    #[test]
    fn sparse_labels_never_overlap_on_narrow_screen() {
        let m = ScaleMapping::new(0, 100, 0, 64);
        let mut filter = SparseLabelFilter::new(2);
        let mut last_right: Option<i32> = None;
        let mut accepted = 0usize;
        for tick in m.ticks(10, 0) {
            let w = 18;
            if filter.accept(tick.position, w) {
                let left = tick.position - w / 2;
                if let Some(prev) = last_right {
                    assert!(left >= prev + 2, "label overlap: left={left} prev={prev}");
                }
                last_right = Some(left + w);
                accepted += 1;
            }
        }
        assert!((2..11).contains(&accepted));
    }
}
