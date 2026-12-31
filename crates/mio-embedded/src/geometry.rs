// Adapted from cpui-render 0.3.0: no_std math, public pixel conversion, local IRect and doctests.
//! Rectangles in logical pixels.

use crate::IRect;

/// A rectangle in logical pixels, with the origin at the top left and `y` pointing down.
///
/// # Examples
///
/// ```
/// # use mio_embedded::Rect;
/// let rect = Rect::new(10.0, 10.0, 100.0, 40.0);
/// assert!(rect.contains(50.0, 20.0));
/// assert_eq!(rect.right(), 110.0);
/// assert_eq!(rect.inset(4.0, 4.0), Rect::new(14.0, 14.0, 92.0, 32.0));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    /// Left edge in logical pixels.
    pub x: f32,
    /// Top edge in logical pixels.
    pub y: f32,
    /// Width in logical pixels.
    pub w: f32,
    /// Height in logical pixels.
    pub h: f32,
}

impl Rect {
    /// Creates a rectangle from its top-left corner and size.
    ///
    /// # Examples
    ///
    /// ```
    /// use mio_embedded::Rect;
    ///
    /// let rect = Rect::new(10.0, 20.0, 100.0, 40.0);
    /// assert_eq!((rect.x, rect.w), (10.0, 100.0));
    /// ```
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }

    /// Returns the x coordinate of the right edge.
    ///
    /// # Examples
    ///
    /// ```
    /// use mio_embedded::Rect;
    ///
    /// assert_eq!(Rect::new(10.0, 0.0, 100.0, 40.0).right(), 110.0);
    /// ```
    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    /// Returns the y coordinate of the bottom edge.
    ///
    /// # Examples
    ///
    /// ```
    /// use mio_embedded::Rect;
    ///
    /// assert_eq!(Rect::new(0.0, 20.0, 100.0, 40.0).bottom(), 60.0);
    /// ```
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    /// Returns whether the point `(x, y)` is inside.
    ///
    /// The right and bottom edges are excluded.
    ///
    /// # Examples
    ///
    /// ```
    /// use mio_embedded::Rect;
    ///
    /// let button = Rect::new(0.0, 0.0, 80.0, 32.0);
    /// assert!(button.contains(40.0, 16.0));
    /// assert!(!button.contains(90.0, 16.0));
    /// ```
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }

    /// Returns the overlap, with 0 width or height when disjoint.
    ///
    /// # Examples
    ///
    /// ```
    /// use mio_embedded::Rect;
    ///
    /// let a = Rect::new(0.0, 0.0, 100.0, 100.0);
    /// let b = Rect::new(50.0, 50.0, 100.0, 100.0);
    /// assert_eq!(a.intersect(b), Rect::new(50.0, 50.0, 50.0, 50.0));
    /// ```
    pub fn intersect(&self, other: Rect) -> Rect {
        let (x, y) = (self.x.max(other.x), self.y.max(other.y));
        let (right, bottom) = (
            self.right().min(other.right()),
            self.bottom().min(other.bottom()),
        );
        Rect::new(x, y, (right - x).max(0.0), (bottom - y).max(0.0))
    }

    /// Returns the rectangle shrunk by `dx` on each side horizontally and `dy` vertically.
    ///
    /// Negative values grow it. Width and height never go below 0.
    ///
    /// # Examples
    ///
    /// ```
    /// use mio_embedded::Rect;
    ///
    /// let card = Rect::new(0.0, 0.0, 200.0, 100.0);
    /// assert_eq!(card.inset(16.0, 8.0), Rect::new(16.0, 8.0, 168.0, 84.0));
    /// ```
    pub fn inset(&self, dx: f32, dy: f32) -> Rect {
        Rect::new(
            self.x + dx,
            self.y + dy,
            (self.w - 2.0 * dx).max(0.0),
            (self.h - 2.0 * dy).max(0.0),
        )
    }

    /// Converts to physical pixels, rounding each edge, so adjacent rectangles leave no gap.
    pub fn to_pixels(self, scale: f32) -> IRect {
        let x0 = pixel_round(self.x * scale);
        let y0 = pixel_round(self.y * scale);
        let x1 = pixel_round(self.right() * scale);
        let y1 = pixel_round(self.bottom() * scale);
        IRect { x0, y0, x1, y1 }
    }

    /// Converts to physical pixels, rounding outward so clips cut no edge pixels.
    pub fn to_pixels_outer(self, scale: f32) -> IRect {
        let x0 = pixel(libm::floorf(self.x * scale));
        let y0 = pixel(libm::floorf(self.y * scale));
        let x1 = pixel(libm::ceilf(self.right() * scale));
        let y1 = pixel(libm::ceilf(self.bottom() * scale));
        IRect { x0, y0, x1, y1 }
    }
}

/// Limit on physical coordinates, leaving headroom against `i32` overflow.
const PIXEL_LIMIT: f32 = (1 << 28) as f32;

/// Converts a rounded coordinate, clamped to [`PIXEL_LIMIT`]; NaN gives 0.
pub(crate) fn pixel(v: f32) -> i32 {
    v.clamp(-PIXEL_LIMIT, PIXEL_LIMIT) as i32
}

/// Rounds half toward +∞ without misrounding values just below `0.5`, so translating coordinates
/// across zero shifts pixels identically.
#[inline]
pub(crate) fn round_half_up(v: f32) -> f32 {
    let floor = libm::floorf(v);
    if v - floor >= 0.5 { floor + 1.0 } else { floor }
}

/// Rounds `v` with [`round_half_up`] and converts to a pixel index.
#[inline]
pub(crate) fn pixel_round(v: f32) -> i32 {
    pixel(round_half_up(v))
}

/// The radii of a rounded rectangle's four corners, in logical pixels.
///
/// A single `f32` converts to the same radius on every corner, and `[f32; 4]` to the corners
/// from the top left, clockwise.
///
/// # Examples
///
/// ```
/// # use mio_embedded::Corners;
/// let tab = Corners { bottom_left: 0.0, bottom_right: 0.0, ..Corners::all(6.0) };
/// assert_eq!(tab, Corners::from([6.0, 6.0, 0.0, 0.0]));
/// assert_eq!(tab.max(), 6.0);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Corners {
    /// Top left.
    pub top_left: f32,
    /// Top right.
    pub top_right: f32,
    /// Bottom right.
    pub bottom_right: f32,
    /// Bottom left.
    pub bottom_left: f32,
}

impl Corners {
    /// The same `radius` on every corner.
    pub const fn all(radius: f32) -> Corners {
        Corners {
            top_left: radius,
            top_right: radius,
            bottom_right: radius,
            bottom_left: radius,
        }
    }

    /// The largest radius.
    pub fn max(self) -> f32 {
        self.to_array().into_iter().fold(0.0, f32::max)
    }

    /// Applies `f` to every radius.
    pub fn map(self, f: impl Fn(f32) -> f32) -> Corners {
        self.to_array().map(f).into()
    }

    /// The radii from the top left, clockwise.
    pub const fn to_array(self) -> [f32; 4] {
        [
            self.top_left,
            self.top_right,
            self.bottom_right,
            self.bottom_left,
        ]
    }

    /// Normalizes corner radii to fit within `width × height` by scaling all four corners
    /// uniformly when any adjacent pair exceeds its shared edge length.
    ///
    /// Negative and non-finite radii are treated as `0.0`. When `width <= 0.0` or
    /// `height <= 0.0` (or non-finite), all returned radii are `0.0`.
    ///
    /// This shared step matches CSS/Godot `StyleBoxFlat` corner clamping so fill, stroke,
    /// hit-testing, and rounded clipping agree without seams.
    pub fn normalized(self, width: f32, height: f32) -> Corners {
        if !(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0) {
            return Corners::all(0.0);
        }

        let sanitize = |r: f32| {
            if r.is_finite() && r > 0.0 { r } else { 0.0 }
        };

        let tl = sanitize(self.top_left);
        let tr = sanitize(self.top_right);
        let br = sanitize(self.bottom_right);
        let bl = sanitize(self.bottom_left);

        let mut scale = 1.0_f32;
        for (sum, len) in [
            (tl + tr, width),
            (bl + br, width),
            (tl + bl, height),
            (tr + br, height),
        ] {
            if sum > len && sum > 0.0 {
                scale = scale.min(len / sum);
            }
        }

        let scaled = |s: f32| Corners {
            top_left: tl * s,
            top_right: tr * s,
            bottom_right: br * s,
            bottom_left: bl * s,
        };

        let mut out = scaled(scale);
        // Guard against 1-ULP overshoot from IEEE-754 rounding while preserving proportion.
        for _ in 0..4 {
            let fits = out.top_left + out.top_right <= width
                && out.bottom_left + out.bottom_right <= width
                && out.top_left + out.bottom_left <= height
                && out.top_right + out.bottom_right <= height;
            if fits || scale <= 0.0 {
                break;
            }
            scale = f32::from_bits(scale.to_bits() - 1);
            out = scaled(scale);
        }
        out
    }

    /// Shrinks every corner radius by `amount`, clamping each to `0.0`.
    pub fn inset(self, amount: f32) -> Corners {
        let d = if amount.is_finite() { amount } else { 0.0 };
        self.map(|r| {
            let v = if r.is_finite() { r - d } else { 0.0 };
            v.max(0.0)
        })
    }
}

impl From<f32> for Corners {
    fn from(radius: f32) -> Corners {
        Corners::all(radius)
    }
}

impl From<[f32; 4]> for Corners {
    fn from([top_left, top_right, bottom_right, bottom_left]: [f32; 4]) -> Corners {
        Corners {
            top_left,
            top_right,
            bottom_right,
            bottom_left,
        }
    }
}

/// Circular display safe area for scanline-width-aware rectangular layout.
///
/// Computes the horizontal span or bounding rectangle usable at a given
/// scanline or vertical band inside a circle shrunk by `padding`.
///
/// All arithmetic is pure integer (`i64`) with floor square root, so every
/// corner `(x0, y0)`, `(x1, y0)`, `(x0, y1)`, `(x1, y1)` of a returned
/// non-empty [`IRect`] lies within the effective radius `radius - padding`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct RoundSafeArea {
    /// Circle center X in pixels.
    pub cx: i32,
    /// Circle center Y in pixels.
    pub cy: i32,
    /// Circle radius in pixels.
    pub radius: i32,
    /// Inward padding in pixels.
    pub padding: i32,
}

impl RoundSafeArea {
    /// Creates a new circular safe area descriptor.
    #[inline]
    pub const fn new(cx: i32, cy: i32, radius: i32, padding: i32) -> Self {
        Self {
            cx,
            cy,
            radius,
            padding,
        }
    }

    /// Returns `radius - padding`, clamped to `0`.
    #[inline]
    pub const fn effective_radius(self) -> i32 {
        let r = self.radius.saturating_sub(self.padding);
        if r > 0 { r } else { 0 }
    }

    /// Returns the usable horizontal interval `(x0, x1)` (half-open `[x0, x1)`)
    /// at scanline `y`, or `None` if `y` has no usable width inside the padded circle.
    #[inline]
    pub const fn span_at_y(self, y: i32) -> Option<(i32, i32)> {
        let r = self.effective_radius() as i64;
        if r <= 0 {
            return None;
        }
        let dy = (y as i64) - (self.cy as i64);
        let dy_abs = if dy < 0 { -dy } else { dy };
        if dy_abs >= r {
            return None;
        }
        let rem = (r * r) - (dy_abs * dy_abs);
        let half_w = isqrt_u64(rem as u64) as i32;
        if half_w <= 0 {
            return None;
        }
        Some((
            self.cx.saturating_sub(half_w),
            self.cx.saturating_add(half_w),
        ))
    }

    /// Returns the widest centered [`IRect`] within vertical band `[y0, y1)`
    /// whose four corners all lie inside or on the padded circle, or
    /// [`IRect::EMPTY`] if no usable width exists.
    #[inline]
    pub const fn rect_for_band(self, y0: i32, y1: i32) -> IRect {
        if y1 <= y0 {
            return IRect::EMPTY;
        }
        let r = self.effective_radius() as i64;
        if r <= 0 {
            return IRect::EMPTY;
        }
        let dy0 = ((y0 as i64) - (self.cy as i64)).abs();
        let dy1 = ((y1 as i64) - (self.cy as i64)).abs();
        let max_dy = if dy0 > dy1 { dy0 } else { dy1 };
        if max_dy >= r {
            return IRect::EMPTY;
        }
        let rem = (r * r) - (max_dy * max_dy);
        let half_w = isqrt_u64(rem as u64) as i32;
        if half_w <= 0 {
            return IRect::EMPTY;
        }
        IRect {
            x0: self.cx.saturating_sub(half_w),
            y0,
            x1: self.cx.saturating_add(half_w),
            y1,
        }
    }
}

/// Floor integer square root for `u64` (const-compatible, `#![no_std]`).
#[inline]
const fn isqrt_u64(n: u64) -> u64 {
    if n < 2 {
        return n;
    }
    let mut x = n;
    let mut y = x.div_ceil(2);
    while y < x {
        x = y;
        y = (x + n / x) / 2;
    }
    x
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_corners_in_circle(area: RoundSafeArea, rect: IRect) {
        let r = area.effective_radius() as i64;
        let r2 = r * r;
        for (x, y) in [
            (rect.x0, rect.y0),
            (rect.x1, rect.y0),
            (rect.x0, rect.y1),
            (rect.x1, rect.y1),
        ] {
            let dx = (x as i64) - (area.cx as i64);
            let dy = (y as i64) - (area.cy as i64);
            assert!(
                dx * dx + dy * dy <= r2,
                "corner ({x}, {y}) outside circle center ({}, {}) r={r}",
                area.cx,
                area.cy
            );
        }
    }

    fn assert_pairs_fit(c: Corners, w: f32, h: f32) {
        assert!(c.top_left >= 0.0 && c.top_right >= 0.0);
        assert!(c.bottom_right >= 0.0 && c.bottom_left >= 0.0);
        assert!(c.top_left + c.top_right <= w);
        assert!(c.bottom_left + c.bottom_right <= w);
        assert!(c.top_left + c.bottom_left <= h);
        assert!(c.top_right + c.bottom_right <= h);
    }

    #[test]
    fn normalized_preserves_fitting_and_sanitizes_invalid() {
        let c = Corners::from([4.0, 6.0, 8.0, 2.0]);
        assert_eq!(c.normalized(40.0, 20.0), c);

        let dirty = Corners::from([-3.0, f32::NAN, f32::INFINITY, 5.0]);
        assert_eq!(
            dirty.normalized(20.0, 20.0),
            Corners::from([0.0, 0.0, 0.0, 5.0])
        );
    }

    #[test]
    fn normalized_scales_unequal_corners_proportionally() {
        let c = Corners::from([10.0, 30.0, 20.0, 0.0]);
        let n = c.normalized(20.0, 100.0);
        // Top edge sum is 40.0 > 20.0 => scale = 0.5
        assert_pairs_fit(n, 20.0, 100.0);
        assert!((n.top_left - 5.0).abs() < 1e-5);
        assert!((n.top_right - 15.0).abs() < 1e-5);
        assert!((n.bottom_right - 10.0).abs() < 1e-5);
        assert_eq!(n.bottom_left, 0.0);
    }

    #[test]
    fn normalized_zero_or_invalid_dimensions() {
        let c = Corners::all(12.0);
        assert_eq!(c.normalized(0.0, 20.0), Corners::all(0.0));
        assert_eq!(c.normalized(20.0, 0.0), Corners::all(0.0));
        assert_eq!(c.normalized(-5.0, 10.0), Corners::all(0.0));
        assert_eq!(c.normalized(f32::NAN, 10.0), Corners::all(0.0));
    }

    #[test]
    fn normalized_thick_border_inner_contour_never_crosses() {
        let rect = Rect::new(0.0, 0.0, 30.0, 20.0);
        let outer = Corners::from([16.0, 10.0, 14.0, 4.0]).normalized(rect.w, rect.h);
        assert_pairs_fit(outer, rect.w, rect.h);

        for border in [0.0, 2.0, 5.0, 10.0, 15.0, 30.0] {
            let inner_rect = rect.inset(border, border);
            let inner = outer.inset(border).normalized(inner_rect.w, inner_rect.h);
            assert_pairs_fit(inner, inner_rect.w, inner_rect.h);
        }
    }

    #[test]
    fn round_safe_area_top_center_bottom_and_outside() {
        // 240x240 round watch face, center (120, 120), radius 120, padding 10 -> eff r = 110.
        let area = RoundSafeArea::new(120, 120, 120, 10);
        assert_eq!(area.effective_radius(), 110);

        // Center band straddling cy: widest available rectangle.
        let center = area.rect_for_band(100, 140);
        assert!(!center.is_empty());
        assert_corners_in_circle(area, center);
        assert_eq!(center.y0, 100);
        assert_eq!(center.y1, 140);

        // Top band near the inner edge.
        let top = area.rect_for_band(20, 50);
        assert!(!top.is_empty());
        assert_corners_in_circle(area, top);
        assert!(top.width() < center.width());

        // Bottom band symmetric to top.
        let bottom = area.rect_for_band(190, 220);
        assert!(!bottom.is_empty());
        assert_corners_in_circle(area, bottom);
        assert_eq!(bottom.width(), top.width());

        // Outside or tangent bands explicitly return empty.
        assert_eq!(area.rect_for_band(0, 10), IRect::EMPTY);
        assert_eq!(area.rect_for_band(230, 240), IRect::EMPTY);
        assert_eq!(area.rect_for_band(10, 20), IRect::EMPTY); // y0=10 => dy=110 == r
        assert_eq!(area.rect_for_band(120, 120), IRect::EMPTY); // inverted/empty band
        assert_eq!(area.span_at_y(10), None);
        assert_eq!(area.span_at_y(230), None);
        assert_eq!(area.span_at_y(120), Some((10, 230)));

        // Padding >= radius yields empty everywhere.
        let empty = RoundSafeArea::new(120, 120, 50, 50);
        assert_eq!(empty.effective_radius(), 0);
        assert_eq!(empty.span_at_y(120), None);
        assert_eq!(empty.rect_for_band(110, 130), IRect::EMPTY);
    }

    #[test]
    fn normalized_continuous_shrink_stays_valid_and_monotone() {
        let base = Corners::from([18.0, 6.0, 12.0, 24.0]);
        let mut prev = base.normalized(100.0, 100.0);
        for size in (0..=100).rev() {
            let s = size as f32;
            let cur = base.normalized(s, s);
            assert_pairs_fit(cur, s, s);
            assert!(cur.top_left <= prev.top_left + 1e-6);
            assert!(cur.top_right <= prev.top_right + 1e-6);
            assert!(cur.bottom_right <= prev.bottom_right + 1e-6);
            assert!(cur.bottom_left <= prev.bottom_left + 1e-6);
            prev = cur;
        }
    }
}
