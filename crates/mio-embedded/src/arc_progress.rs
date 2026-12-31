//! Fixed-point circular progress ring with incremental changed-arc updates.
//!
//! Designed for `#![no_std]`, zero-heap embedded targets. Uses integer-only
//! geometry and small static lookup tables (no floating point, no heap
//! allocation, no temporary pixel buffers).
//!
//! Unlike [`crate::Ui::gauge`] (ticked dial with needle), [`ArcProgress`]
//! renders a clean ring inside a square bounding box, reserves an inner text
//! rectangle via [`ArcProgress::center_rect`], and supports pixel-exact
//! incremental updates via [`ArcProgress::update_delta`].

use crate::IRect;
use crate::pixel::Color;
use crate::surface::Canvas;

/// Fixed-point `Q16` unit (`1.0`).
const Q16_ONE: i32 = 1 << 16;

/// Quarter-wave sine table in Q16 fixed-point at 5-degree intervals (`0°..=90°`).
const SIN_Q16_5DEG: [i32; 19] = [
    0, 5712, 11380, 16962, 22415, 27697, 32768, 37590, 42126, 46341, 50203, 53684, 56756, 59396,
    61584, 63303, 64540, 65287, 65536,
];

/// First-octant `atan(i / 16)` table in tenths of a degree (`0..=450`).
const ATAN_DEG10_16: [u16; 17] = [
    0, 36, 71, 106, 140, 174, 206, 236, 266, 294, 320, 345, 369, 391, 412, 432, 450,
];

/// Returns `(sin, cos)` in Q16 fixed-point for an angle in tenths of a degree.
#[inline]
pub fn sin_cos_deg10_q16(deg10: i32) -> (i32, i32) {
    let a = deg10.rem_euclid(3600);
    let sin = sin_deg10_q16(a);
    let cos = sin_deg10_q16((a + 900).rem_euclid(3600));
    (sin, cos)
}

#[inline]
fn sin_deg10_q16(a_0_3600: i32) -> i32 {
    let (quad, off) = (a_0_3600 / 900, a_0_3600 % 900);
    let q_deg10 = match quad {
        0 => off,
        1 => 900 - off,
        2 => off,
        _ => 900 - off,
    };
    let idx = (q_deg10 / 50) as usize;
    let rem = q_deg10 % 50;
    let v0 = SIN_Q16_5DEG[idx];
    let mag = if idx + 1 < SIN_Q16_5DEG.len() && rem != 0 {
        let v1 = SIN_Q16_5DEG[idx + 1];
        v0 + ((v1 - v0) * rem) / 50
    } else {
        v0
    };
    if quad >= 2 { -mag } else { mag }
}

/// Integer `atan2(dy, dx)` returning tenths of a degree in `0..3600`.
#[inline]
pub fn atan2_deg10(dy: i32, dx: i32) -> i32 {
    if dx == 0 && dy == 0 {
        return 0;
    }
    let ax = dx.unsigned_abs() as u64;
    let ay = dy.unsigned_abs() as u64;
    let (base, swapped) = if ax >= ay {
        (atan_unit_deg10((ay << 16) / ax), false)
    } else {
        (atan_unit_deg10((ax << 16) / ay), true)
    };
    let q1 = if swapped { 900 - base } else { base };
    let angle = match (dx >= 0, dy >= 0) {
        (true, true) => q1,
        (false, true) => 1800 - q1,
        (false, false) => 1800 + q1,
        (true, false) => 3600 - q1,
    };
    angle.rem_euclid(3600)
}

#[inline]
fn atan_unit_deg10(t_q16: u64) -> i32 {
    let scaled = t_q16 * 16;
    let idx = (scaled >> 16).min(16) as usize;
    let frac = (scaled & 0xFFFF) as i32;
    let v0 = ATAN_DEG10_16[idx] as i32;
    if idx + 1 < ATAN_DEG10_16.len() && frac != 0 {
        let v1 = ATAN_DEG10_16[idx + 1] as i32;
        v0 + ((v1 - v0) * frac) / Q16_ONE
    } else {
        v0
    }
}

/// Fixed-point circular progress ring configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArcProgress {
    /// Ring center X coordinate in pixels.
    pub cx: i32,
    /// Ring center Y coordinate in pixels.
    pub cy: i32,
    /// Outer radius in pixels.
    pub outer_radius: u16,
    /// Ring stroke thickness in pixels (clamped to `outer_radius`).
    pub thickness: u16,
    /// Start angle in degrees (`0` = 3 o'clock, `-90` = 12 o'clock, clockwise positive).
    pub start_deg: i16,
    /// Total arc sweep in degrees (`0..=360`).
    pub sweep_deg: u16,
}

impl ArcProgress {
    /// Creates a full 360° circular progress ring starting at 12 o'clock (`-90°`).
    #[inline]
    pub const fn full_circle(cx: i32, cy: i32, outer_radius: u16, thickness: u16) -> Self {
        Self {
            cx,
            cy,
            outer_radius,
            thickness,
            start_deg: -90,
            sweep_deg: 360,
        }
    }

    /// Creates a custom arc progress ring with arbitrary start and sweep angles.
    #[inline]
    pub const fn new(
        cx: i32,
        cy: i32,
        outer_radius: u16,
        thickness: u16,
        start_deg: i16,
        sweep_deg: u16,
    ) -> Self {
        let clamped_sweep = if sweep_deg > 360 { 360 } else { sweep_deg };
        Self {
            cx,
            cy,
            outer_radius,
            thickness,
            start_deg,
            sweep_deg: clamped_sweep,
        }
    }

    /// Inner radius in pixels.
    #[inline]
    pub const fn inner_radius(&self) -> u16 {
        self.outer_radius.saturating_sub(self.thickness)
    }

    /// Full square bounding rectangle of the ring.
    #[inline]
    pub const fn bounds(&self) -> IRect {
        let r = self.outer_radius as i32;
        IRect {
            x0: self.cx - r,
            y0: self.cy - r,
            x1: self.cx + r + 1,
            y1: self.cy + r + 1,
        }
    }

    /// Inscribed square inside the inner ring hole, reserved for center text/icon.
    #[inline]
    pub const fn center_rect(&self) -> IRect {
        // Inscribed square half-side = inner_radius * sqrt(2) / 2 ~= 0.7071
        let r = self.inner_radius() as i32;
        let half = (r * 181) / 256;
        IRect {
            x0: self.cx - half,
            y0: self.cy - half,
            x1: self.cx + half + 1,
            y1: self.cy + half + 1,
        }
    }

    /// Returns the color for pixel `(px, py)` at `percent` (`0..=100`), or `None`
    /// if the pixel lies outside the ring track.
    #[inline]
    pub fn pixel_color_at(
        &self,
        px: i32,
        py: i32,
        percent: u8,
        active_color: Color,
        track_color: Color,
    ) -> Option<Color> {
        let dx = px - self.cx;
        let dy = py - self.cy;
        let dist2 = (dx as i64) * (dx as i64) + (dy as i64) * (dy as i64);
        let r_out = self.outer_radius as i64;
        let r_in = self.inner_radius() as i64;
        if r_out == 0 || dist2 > r_out * r_out || dist2 < r_in * r_in {
            return None;
        }

        let sweep10 = (self.sweep_deg.min(360) as i32) * 10;
        let start10 = (self.start_deg as i32).rem_euclid(360) * 10;
        let pct = percent.min(100) as i32;
        let active_sweep10 = (sweep10 * pct) / 100;

        if sweep10 < 3600 {
            let rel = (atan2_deg10(dy, dx) - start10).rem_euclid(3600);
            if rel > sweep10 {
                return None;
            }
            if pct == 0 {
                return Some(track_color);
            }
            if pct == 100 || rel <= active_sweep10 {
                return Some(active_color);
            }
            return Some(track_color);
        }

        if pct == 0 {
            return Some(track_color);
        }
        if pct == 100 {
            return Some(active_color);
        }
        let rel = (atan2_deg10(dy, dx) - start10).rem_euclid(3600);
        if rel <= active_sweep10 {
            Some(active_color)
        } else {
            Some(track_color)
        }
    }

    /// Draws the complete ring at `percent` (`0..=100`).
    ///
    /// Returns the number of pixels written.
    pub fn draw_full<C: Canvas + ?Sized>(
        &self,
        canvas: &mut C,
        percent: u8,
        active_color: Color,
        track_color: Color,
    ) -> usize {
        let b = self.bounds();
        let mut written = 0usize;
        for y in b.y0..b.y1 {
            for x in b.x0..b.x1 {
                if let Some(c) = self.pixel_color_at(x, y, percent, active_color, track_color) {
                    canvas.set_pixel(x, y, c);
                    written += 1;
                }
            }
        }
        written
    }

    /// Computes the tight bounding rectangle covering the changed arc segment
    /// between `prev_percent` and `next_percent` (including 1px end-cap margin).
    pub fn delta_dirty_rect(&self, prev_percent: u8, next_percent: u8) -> IRect {
        let p0 = prev_percent.min(100) as i32;
        let p1 = next_percent.min(100) as i32;
        if p0 == p1 || self.outer_radius == 0 {
            return IRect::EMPTY;
        }
        let (p_min, p_max) = if p0 < p1 { (p0, p1) } else { (p1, p0) };
        let sweep10 = (self.sweep_deg.min(360) as i32) * 10;
        let start10 = (self.start_deg as i32).rem_euclid(360) * 10;
        let a0 = start10 + (sweep10 * p_min) / 100;
        let a1 = start10 + (sweep10 * p_max) / 100;

        let mut min_x = i32::MAX;
        let mut min_y = i32::MAX;
        let mut max_x = i32::MIN;
        let mut max_y = i32::MIN;

        let r_out = self.outer_radius as i32;
        let r_in = self.inner_radius() as i32;

        let mut include_angle = |deg10: i32| {
            let (s, c) = sin_cos_deg10_q16(deg10);
            for r in [r_in, r_out] {
                let x = self.cx + (r * c) / Q16_ONE;
                let y = self.cy + (r * s) / Q16_ONE;
                if x < min_x {
                    min_x = x;
                }
                if y < min_y {
                    min_y = y;
                }
                if x > max_x {
                    max_x = x;
                }
                if y > max_y {
                    max_y = y;
                }
            }
        };

        include_angle(a0);
        include_angle(a1);

        // Include any cardinal extrema (0°, 90°, 180°, 270°) strictly inside [a0, a1].
        let span = a1 - a0;
        for cardinal in [0, 900, 1800, 2700] {
            let offset = (cardinal - a0).rem_euclid(3600);
            if offset <= span {
                include_angle(cardinal);
            }
        }

        let b = self.bounds();
        // Pad by 2px to safely cover rounding and end-cap boundaries.
        IRect {
            x0: (min_x - 2).max(b.x0),
            y0: (min_y - 2).max(b.y0),
            x1: (max_x + 3).min(b.x1),
            y1: (max_y + 3).min(b.y1),
        }
    }

    /// Incrementally updates only the changed arc segment and end caps from
    /// `prev_percent` to `next_percent`.
    ///
    /// Guarantees pixel-for-pixel equality with [`Self::draw_full`] for empty
    /// rings, full rings, zero-crossing start angles, and backwards progress.
    ///
    /// Returns `(dirty_rect, pixels_written)`.
    pub fn update_delta<C: Canvas + ?Sized>(
        &self,
        canvas: &mut C,
        prev_percent: u8,
        next_percent: u8,
        active_color: Color,
        track_color: Color,
    ) -> (IRect, usize) {
        let dirty = self.delta_dirty_rect(prev_percent, next_percent);
        if dirty.is_empty() {
            return (IRect::EMPTY, 0);
        }
        let mut written = 0usize;
        for y in dirty.y0..dirty.y1 {
            for x in dirty.x0..dirty.x1 {
                if let Some(c) = self.pixel_color_at(x, y, next_percent, active_color, track_color)
                {
                    canvas.set_pixel(x, y, c);
                    written += 1;
                }
            }
        }
        (dirty, written)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestCanvas {
        w: i32,
        h: i32,
        pixels: [Color; 64 * 64],
    }

    impl TestCanvas {
        fn new(w: i32, h: i32) -> Self {
            Self {
                w,
                h,
                pixels: [Color::BLACK; 64 * 64],
            }
        }

        fn clear(&mut self) {
            self.pixels.fill(Color::BLACK);
        }
    }

    impl Canvas for TestCanvas {
        fn clip_rect(&self) -> IRect {
            IRect::new(0, 0, self.w, self.h)
        }

        fn clear(&mut self, color: Color) {
            self.pixels.fill(color);
        }

        fn set_pixel(&mut self, x: i32, y: i32, color: Color) {
            if x >= 0 && y >= 0 && x < self.w && y < self.h {
                self.pixels[(y * self.w + x) as usize] = color;
            }
        }
    }

    fn assert_canvas_eq(a: &TestCanvas, b: &TestCanvas) {
        assert_eq!(a.pixels, b.pixels, "incremental canvas must match full draw");
    }

    #[test]
    fn empty_and_full_ring_match_incremental() {
        let ring = ArcProgress::full_circle(32, 32, 20, 4);
        let active = Color::rgb(0, 200, 80);
        let track = Color::rgb(64, 64, 64);

        let mut full = TestCanvas::new(64, 64);
        let mut inc = TestCanvas::new(64, 64);

        ring.draw_full(&mut full, 0, active, track);
        ring.draw_full(&mut inc, 0, active, track);
        assert_canvas_eq(&full, &inc);

        let (dirty, _) = ring.update_delta(&mut inc, 0, 100, active, track);
        assert!(!dirty.is_empty());
        full.clear();
        ring.draw_full(&mut full, 100, active, track);
        assert_canvas_eq(&full, &inc);

        let (dirty_back, _) = ring.update_delta(&mut inc, 100, 0, active, track);
        assert!(!dirty_back.is_empty());
        full.clear();
        ring.draw_full(&mut full, 0, active, track);
        assert_canvas_eq(&full, &inc);
    }

    #[test]
    fn crossing_zero_angle_and_backwards_progress() {
        let ring = ArcProgress::new(32, 32, 22, 5, 300, 180);
        let active = Color::rgb(0, 200, 220);
        let track = Color::rgb(96, 96, 96);

        let mut full = TestCanvas::new(64, 64);
        let mut inc = TestCanvas::new(64, 64);

        ring.draw_full(&mut inc, 20, active, track);
        let (dirty_fwd, written_fwd) = ring.update_delta(&mut inc, 20, 75, active, track);
        assert!(!dirty_fwd.is_empty());
        assert!(written_fwd > 0);
        ring.draw_full(&mut full, 75, active, track);
        assert_canvas_eq(&full, &inc);

        // Backwards progress
        let (dirty_rev, written_rev) = ring.update_delta(&mut inc, 75, 10, active, track);
        assert!(!dirty_rev.is_empty());
        assert!(written_rev > 0);
        full.clear();
        ring.draw_full(&mut full, 10, active, track);
        assert_canvas_eq(&full, &inc);
    }

    #[test]
    fn delta_writes_fewer_pixels_than_full_ring() {
        let ring = ArcProgress::full_circle(32, 32, 24, 5);
        let active = Color::rgb(0, 200, 80);
        let track = Color::rgb(64, 64, 64);

        let mut full = TestCanvas::new(64, 64);
        let mut inc = TestCanvas::new(64, 64);

        let full_written = ring.draw_full(&mut full, 50, active, track);
        ring.draw_full(&mut inc, 50, active, track);
        let (dirty, delta_written) = ring.update_delta(&mut inc, 50, 58, active, track);

        assert!(!dirty.is_empty());
        assert!(
            delta_written < full_written / 2,
            "expected delta ({delta_written}) < half of full ({full_written})"
        );
        full.clear();
        ring.draw_full(&mut full, 58, active, track);
        assert_canvas_eq(&full, &inc);
    }

    #[test]
    fn unchanged_percent_returns_empty_dirty_rect() {
        let ring = ArcProgress::full_circle(32, 32, 18, 4);
        let mut inc = TestCanvas::new(64, 64);
        let (dirty, written) = ring.update_delta(
            &mut inc,
            42,
            42,
            Color::rgb(0, 200, 80),
            Color::rgb(96, 96, 96),
        );
        assert_eq!(dirty, IRect::EMPTY);
        assert_eq!(written, 0);
    }

    #[test]
    fn center_rect_is_inside_inner_radius() {
        let ring = ArcProgress::full_circle(32, 32, 20, 4);
        let inner = ring.center_rect();
        assert!(!inner.is_empty());
        assert!(inner.width() > 0 && inner.height() > 0);
        let r_in = ring.inner_radius() as i32;
        for (x, y) in [
            (inner.x0, inner.y0),
            (inner.x1 - 1, inner.y0),
            (inner.x0, inner.y1 - 1),
            (inner.x1 - 1, inner.y1 - 1),
        ] {
            let dx = x - ring.cx;
            let dy = y - ring.cy;
            assert!(dx * dx + dy * dy <= r_in * r_in);
        }
    }
}
