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

/// 2D affine transform around a pivot with rotation, scale, and translation.
///
/// Designed for conservative dirty-rectangle bounds of rotating pointers/needles and scaled or
/// rotated icons in `#![no_std]` code with zero heap allocation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform2D {
    /// Transform center (pivot) in logical pixels.
    pub pivot: (f32, f32),
    /// Clockwise rotation angle in degrees.
    pub angle_deg: f32,
    /// Horizontal and vertical scale factors applied relative to `pivot`.
    pub scale: (f32, f32),
    /// Post-rotation translation offset in logical pixels.
    pub translation: (f32, f32),
}

impl Default for Transform2D {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Transform2D {
    /// Identity transform centered at the origin.
    pub const IDENTITY: Self = Self {
        pivot: (0.0, 0.0),
        angle_deg: 0.0,
        scale: (1.0, 1.0),
        translation: (0.0, 0.0),
    };

    /// Creates a pure clockwise rotation around `(pivot_x, pivot_y)`.
    #[inline]
    pub const fn rotate_around(pivot_x: f32, pivot_y: f32, angle_deg: f32) -> Self {
        Self {
            pivot: (pivot_x, pivot_y),
            angle_deg,
            scale: (1.0, 1.0),
            translation: (0.0, 0.0),
        }
    }

    /// Creates a rotation and scale around `(pivot_x, pivot_y)`.
    #[inline]
    pub const fn rotate_scale_around(
        pivot_x: f32,
        pivot_y: f32,
        angle_deg: f32,
        scale_x: f32,
        scale_y: f32,
    ) -> Self {
        Self {
            pivot: (pivot_x, pivot_y),
            angle_deg,
            scale: (scale_x, scale_y),
            translation: (0.0, 0.0),
        }
    }

    /// Returns a copy with an added post-rotation translation `(tx, ty)`.
    #[inline]
    pub const fn with_translation(mut self, tx: f32, ty: f32) -> Self {
        self.translation = (tx, ty);
        self
    }

    /// Transforms a single point `(x, y)` using `scale`, clockwise rotation around `pivot`,
    /// and then `translation`.
    #[inline]
    pub fn map_point(self, x: f32, y: f32) -> (f32, f32) {
        let rad = self.angle_deg * (core::f32::consts::PI / 180.0);
        let (sin_a, cos_a) = libm::sincosf(rad);
        let dx = (x - self.pivot.0) * self.scale.0;
        let dy = (y - self.pivot.1) * self.scale.1;
        (
            self.pivot.0 + dx * cos_a - dy * sin_a + self.translation.0,
            self.pivot.1 + dx * sin_a + dy * cos_a + self.translation.1,
        )
    }

    /// Computes a conservative logical-pixel axis-aligned bounding box for `rect` under `self`,
    /// padded outward by half of `stroke_width` plus `aa_margin` on every side.
    pub fn transform_rect_bounds(self, rect: Rect, stroke_width: f32, aa_margin: f32) -> Rect {
        let corners = [
            (rect.x, rect.y),
            (rect.right(), rect.y),
            (rect.right(), rect.bottom()),
            (rect.x, rect.bottom()),
        ];
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for (cx, cy) in corners {
            let (px, py) = self.map_point(cx, cy);
            min_x = min_x.min(px);
            min_y = min_y.min(py);
            max_x = max_x.max(px);
            max_y = max_y.max(py);
        }
        let pad = stroke_width.max(0.0) * 0.5 + aa_margin.max(0.0);
        Rect::new(
            min_x - pad,
            min_y - pad,
            (max_x - min_x) + 2.0 * pad,
            (max_y - min_y) + 2.0 * pad,
        )
    }

    /// Computes conservative physical-pixel dirty bounds for `rect` under `self`,
    /// rounding outward so edge and anti-aliased pixels are never clipped.
    #[inline]
    pub fn dirty_bounds_px(
        self,
        rect: Rect,
        stroke_width: f32,
        aa_margin: f32,
        pixel_scale: f32,
    ) -> IRect {
        self.transform_rect_bounds(rect, stroke_width, aa_margin)
            .to_pixels_outer(pixel_scale)
    }

    /// Computes the conservative physical-pixel damage rectangle covering both the previous
    /// and current frame transforms of `rect`, optionally clipped to `clip`.
    #[inline]
    pub fn frame_damage_px(
        prev: Self,
        curr: Self,
        rect: Rect,
        stroke_width: f32,
        aa_margin: f32,
        pixel_scale: f32,
        clip: Option<IRect>,
    ) -> IRect {
        let a = prev.dirty_bounds_px(rect, stroke_width, aa_margin, pixel_scale);
        let b = curr.dirty_bounds_px(rect, stroke_width, aa_margin, pixel_scale);
        let u = a.union(b);
        match clip {
            Some(c) => u.intersect(c),
            None => u,
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transform_full_circle_contains_all_corners_and_padding() {
        let needle = Rect::new(40.0, 10.0, 4.0, 30.0);
        let stroke = 2.0;
        let aa = 1.0;
        let pad = stroke * 0.5 + aa;

        // Centered and off-center pivots, including negative coordinates.
        for pivot in [(42.0, 25.0), (42.0, 40.0), (-12.5, -8.25)] {
            for deg in (0..360).step_by(15) {
                let t = Transform2D::rotate_around(pivot.0, pivot.1, deg as f32);
                let bounds = t.dirty_bounds_px(needle, stroke, aa, 1.0);
                for (cx, cy) in [
                    (needle.x, needle.y),
                    (needle.right(), needle.y),
                    (needle.right(), needle.bottom()),
                    (needle.x, needle.bottom()),
                ] {
                    let (px, py) = t.map_point(cx, cy);
                    assert!(bounds.contains(libm::floorf(px - pad) as i32, libm::floorf(py - pad) as i32));
                    assert!(bounds.contains(
                        libm::ceilf(px + pad) as i32 - 1,
                        libm::ceilf(py + pad) as i32 - 1
                    ));
                }
            }
        }
    }

    #[test]
    fn frame_damage_covers_prev_and_curr_with_clipping_and_scale() {
        let icon = Rect::new(-8.0, -8.0, 16.0, 16.0);
        let prev = Transform2D::rotate_scale_around(0.0, 0.0, 0.0, 1.5, 1.0);
        let curr = Transform2D::rotate_scale_around(0.0, 0.0, 45.0, 1.5, 1.0)
            .with_translation(12.0, 6.0);
        let viewport = IRect::new(0, 0, 128, 64);

        let full = Transform2D::frame_damage_px(prev, curr, icon, 2.0, 1.0, 1.0, None);
        let clipped = Transform2D::frame_damage_px(prev, curr, icon, 2.0, 1.0, 1.0, Some(viewport));

        assert!(full.x0 < 0 && full.y0 < 0);
        assert_eq!(clipped, full.intersect(viewport));
        assert!(clipped.x0 >= 0 && clipped.y0 >= 0);
        assert!(clipped.x1 <= 128 && clipped.y1 <= 64);

        let prev_px = prev.dirty_bounds_px(icon, 2.0, 1.0, 1.0);
        let curr_px = curr.dirty_bounds_px(icon, 2.0, 1.0, 1.0);
        assert!(full.x0 <= prev_px.x0 && full.y0 <= prev_px.y0);
        assert!(full.x1 >= prev_px.x1 && full.y1 >= prev_px.y1);
        assert!(full.x0 <= curr_px.x0 && full.y0 <= curr_px.y0);
        assert!(full.x1 >= curr_px.x1 && full.y1 >= curr_px.y1);

        // Overdraw ratio on a 16x16 upright box with 1.5x scale should stay bounded.
        let upright = prev.dirty_bounds_px(icon, 2.0, 1.0, 1.0);
        let box_area = (upright.width() * upright.height()) as f32;
        let scaled_area = (icon.w * 1.5) * (icon.h * 1.0);
        let ratio = box_area / scaled_area;
        assert!((1.0..2.0).contains(&ratio), "unexpected overdraw ratio: {ratio}");
    }
}
