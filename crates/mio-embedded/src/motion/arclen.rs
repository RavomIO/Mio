//! Fixed-capacity `#![no_std]` polyline arc-length lookup table for uniform-speed path motion.
//!
//! Maps a distance (or Q16 progress) along a polyline to `(x, y)` coordinates using integer
//! square roots and binary search over cumulative segment lengths. Zero heap allocation, zero
//! floating-point math, and `O(log N)` query time.

use super::fixed::Q16_ONE_I32;

/// Fixed-capacity polyline arc-length table with up to `N` vertices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArcLengthPath<const N: usize> {
    points: [(i32, i32); N],
    cum_len: [u32; N],
    len: usize,
    total_len: u32,
    closed: bool,
}

impl<const N: usize> ArcLengthPath<N> {
    /// Builds an arc-length table from `points`.
    ///
    /// Returns `None` if `points` is empty or exceeds capacity `N`.
    /// If `closed` is `true`, an implicit closing segment from the last point back to the
    /// first point is included in [`Self::total_length`].
    pub fn from_points(points: &[(i32, i32)], closed: bool) -> Option<Self> {
        if points.is_empty() || points.len() > N {
            return None;
        }
        let mut pts = [(0i32, 0i32); N];
        let mut cum = [0u32; N];
        let len = points.len();
        pts[0] = points[0];
        cum[0] = 0;

        let mut acc: u32 = 0;
        let mut i = 1;
        while i < len {
            pts[i] = points[i];
            acc = acc.saturating_add(segment_len(pts[i - 1], pts[i]));
            cum[i] = acc;
            i += 1;
        }

        let total_len = if closed && len > 1 {
            acc.saturating_add(segment_len(pts[len - 1], pts[0]))
        } else {
            acc
        };

        Some(Self {
            points: pts,
            cum_len: cum,
            len,
            total_len,
            closed,
        })
    }

    /// Maximum vertex capacity `N`.
    #[inline]
    pub const fn capacity() -> usize {
        N
    }

    /// Number of vertices stored in the table.
    #[inline]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` if the path contains no vertices.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns `true` if the path implicitly connects the last vertex back to the first.
    #[inline]
    pub const fn is_closed(&self) -> bool {
        self.closed
    }

    /// Total arc length across all segments (including closing segment if `closed`).
    #[inline]
    pub const fn total_length(&self) -> u32 {
        self.total_len
    }

    /// Samples `(x, y)` at arc-length `distance` from the start vertex.
    ///
    /// - For open paths, `distance` is clamped to `[0, total_length]`.
    /// - For closed paths, `distance` wraps modulo `total_length`.
    /// - Duplicate consecutive points (zero-length segments) are skipped cleanly.
    pub fn sample_at_distance(&self, distance: u32) -> (i32, i32) {
        if self.len == 0 {
            return (0, 0);
        }
        if self.len == 1 || self.total_len == 0 {
            return self.points[0];
        }

        let d = if self.closed {
            distance % self.total_len
        } else {
            let clamped = distance.min(self.total_len);
            if clamped == self.total_len {
                return self.points[self.len - 1];
            }
            clamped
        };

        if d == 0 {
            return self.points[0];
        }

        let last_cum = self.cum_len[self.len - 1];
        if self.closed && d >= last_cum {
            let seg = self.total_len - last_cum;
            if seg == 0 {
                return self.points[0];
            }
            return lerp_point(self.points[self.len - 1], self.points[0], d - last_cum, seg);
        }

        // Binary search for the largest index `lo` with `cum_len[lo] <= d < cum_len[lo + 1]`.
        let mut lo = 0usize;
        let mut hi = self.len - 1;
        while lo + 1 < hi {
            let mid = lo + (hi - lo) / 2;
            if self.cum_len[mid] <= d {
                lo = mid;
            } else {
                hi = mid;
            }
        }

        // Advance past any zero-length duplicate segments at `lo`.
        while lo + 1 < self.len && self.cum_len[lo + 1] == self.cum_len[lo] {
            lo += 1;
        }
        if lo + 1 >= self.len {
            return self.points[self.len - 1];
        }

        let s0 = self.cum_len[lo];
        let seg = self.cum_len[lo + 1] - s0;
        if seg == 0 {
            return self.points[lo + 1];
        }
        lerp_point(self.points[lo], self.points[lo + 1], d - s0, seg)
    }

    /// Samples `(x, y)` in reverse traversal from the end vertex toward the start vertex.
    pub fn sample_reverse_at_distance(&self, distance: u32) -> (i32, i32) {
        if self.total_len == 0 || self.len <= 1 {
            return self.points.first().copied().unwrap_or((0, 0));
        }
        let d = if self.closed {
            let rem = distance % self.total_len;
            if rem == 0 { 0 } else { self.total_len - rem }
        } else {
            self.total_len.saturating_sub(distance)
        };
        self.sample_at_distance(d)
    }

    /// Samples `(x, y)` at signed Q16 progress `t_q16` (`65536 == 1.0`).
    ///
    /// - For open paths, `t_q16` is clamped to `[0, 65536]`.
    /// - For closed paths, `t_q16` wraps modulo `65536` (supporting negative reverse progress).
    pub fn sample_at_progress_q16(&self, t_q16: i32) -> (i32, i32) {
        if self.total_len == 0 || self.len <= 1 {
            return self.points.first().copied().unwrap_or((0, 0));
        }
        let t = if self.closed {
            t_q16.rem_euclid(Q16_ONE_I32) as u64
        } else {
            t_q16.clamp(0, Q16_ONE_I32) as u64
        };
        let d = ((self.total_len as u64 * t + 32_768) >> 16) as u32;
        self.sample_at_distance(d)
    }
}

/// Integer Euclidean length between two 2D points, rounded to nearest integer.
#[inline]
fn segment_len(a: (i32, i32), b: (i32, i32)) -> u32 {
    let dx = (b.0 as i64 - a.0 as i64).unsigned_abs();
    let dy = (b.1 as i64 - a.1 as i64).unsigned_abs();
    let dist_sq = dx.saturating_mul(dx).saturating_add(dy.saturating_mul(dy));
    isqrt_u64_rounded(dist_sq)
}

/// Rounded integer square root of `n`.
#[inline]
fn isqrt_u64_rounded(n: u64) -> u32 {
    if n == 0 {
        return 0;
    }
    let mut root = n.isqrt();
    // Round up if (root + 0.5)^2 <= n  <=>  root^2 + root < n
    if root.saturating_mul(root).saturating_add(root) < n {
        root = root.saturating_add(1);
    }
    root.min(u32::MAX as u64) as u32
}

/// Linearly interpolates between `a` and `b` at `offset / seg_len` with symmetric rounding.
#[inline]
fn lerp_point(a: (i32, i32), b: (i32, i32), offset: u32, seg_len: u32) -> (i32, i32) {
    let half = (seg_len / 2) as i64;
    let denom = seg_len as i64;
    let off = offset as i64;

    let lerp_axis = |p0: i32, p1: i32| -> i32 {
        let delta = p1 as i64 - p0 as i64;
        let num = delta * off;
        let rounded = if num >= 0 {
            (num + half) / denom
        } else {
            (num - half) / denom
        };
        (p0 as i64 + rounded) as i32
    };

    (lerp_axis(a.0, b.0), lerp_axis(a.1, b.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_overflow_capacity() {
        assert_eq!(ArcLengthPath::<4>::from_points(&[], false), None);
        let too_many = [(0, 0), (1, 0), (2, 0), (3, 0), (4, 0)];
        assert_eq!(ArcLengthPath::<4>::from_points(&too_many, false), None);
    }

    #[test]
    fn uneven_segments_uniform_speed() {
        // Segment 0: length 10, Segment 1: length 90 -> total 100.
        let path = ArcLengthPath::<4>::from_points(&[(0, 0), (10, 0), (100, 0)], false).unwrap();
        assert_eq!(path.total_length(), 100);
        assert_eq!(path.sample_at_distance(0), (0, 0));
        assert_eq!(path.sample_at_distance(25), (25, 0));
        assert_eq!(path.sample_at_distance(50), (50, 0));
        assert_eq!(path.sample_at_distance(100), (100, 0));
        // Clamped past end.
        assert_eq!(path.sample_at_distance(150), (100, 0));
        // Progress Q16 matches distance linearly.
        assert_eq!(path.sample_at_progress_q16(Q16_ONE_I32 / 2), (50, 0));
    }

    #[test]
    fn duplicate_points_and_zero_length_segments() {
        let path = ArcLengthPath::<6>::from_points(
            &[(0, 0), (0, 0), (30, 40), (30, 40), (30, 40)],
            false,
        )
        .unwrap();
        // 3-4-5 triangle scaled by 10 -> length 50.
        assert_eq!(path.total_length(), 50);
        assert_eq!(path.sample_at_distance(0), (0, 0));
        assert_eq!(path.sample_at_distance(25), (15, 20));
        assert_eq!(path.sample_at_distance(50), (30, 40));

        // All identical points.
        let degenerate = ArcLengthPath::<4>::from_points(&[(7, 9), (7, 9)], false).unwrap();
        assert_eq!(degenerate.total_length(), 0);
        assert_eq!(degenerate.sample_at_distance(10), (7, 9));
        assert_eq!(degenerate.sample_reverse_at_distance(10), (7, 9));
    }

    #[test]
    fn closed_loop_wrapping() {
        // 100x50 rectangle -> perimeter 300.
        let path = ArcLengthPath::<4>::from_points(
            &[(0, 0), (100, 0), (100, 50), (0, 50)],
            true,
        )
        .unwrap();
        assert!(path.is_closed());
        assert_eq!(path.total_length(), 300);
        assert_eq!(path.sample_at_distance(0), (0, 0));
        assert_eq!(path.sample_at_distance(100), (100, 0));
        assert_eq!(path.sample_at_distance(150), (100, 50));
        assert_eq!(path.sample_at_distance(250), (0, 50));
        assert_eq!(path.sample_at_distance(300), (0, 0));
        // Closing segment midpoint.
        assert_eq!(path.sample_at_distance(275), (0, 25));
        // Negative progress wraps in reverse on closed loop.
        assert_eq!(path.sample_at_progress_q16(-(Q16_ONE_I32 / 12)), (0, 25));
    }

    #[test]
    fn reverse_traversal_endpoints_and_midpoint() {
        let path = ArcLengthPath::<4>::from_points(&[(0, 0), (10, 0), (100, 0)], false).unwrap();
        assert_eq!(path.sample_reverse_at_distance(0), (100, 0));
        assert_eq!(path.sample_reverse_at_distance(50), (50, 0));
        assert_eq!(path.sample_reverse_at_distance(90), (10, 0));
        assert_eq!(path.sample_reverse_at_distance(100), (0, 0));
        assert_eq!(path.sample_reverse_at_distance(200), (0, 0));
    }
}
