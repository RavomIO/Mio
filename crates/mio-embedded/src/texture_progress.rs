//! Layered textured progress indicator (inspired by Godot's `TextureProgressBar`).
//!
//! Composes three optional/shared bitmap layers without storing per-percentage frames:
//! - `under`: static background / trough layer.
//! - `progress`: value-driven fill layer clipped along [`FillDirection`].
//! - `over`: fixed top decorative overlay, always replayed last inside the damaged region.
//!
//! Supports optional 1-bpp row-packed transparency masks (`TextureMask`) so transparent
//! cutouts never leak color, bidirectional clipping, and zero-commit updates when the
//! quantized fill length is unchanged.

use crate::IRect;
use crate::pixel::Color;
use crate::surface::Canvas;

/// Fill direction for [`TextureProgress`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum FillDirection {
    /// Fills from left (`x = 0`) to right (`x = width`).
    #[default]
    LeftToRight,
    /// Fills from right (`x = width`) to left (`x = 0`).
    RightToLeft,
    /// Fills from top (`y = 0`) to bottom (`y = height`).
    TopToBottom,
    /// Fills from bottom (`y = height`) to top (`y = 0`).
    BottomToTop,
}

/// Optional 1-bpp row-packed (MSB-first per byte) transparency mask.
///
/// A set bit (`1`) marks an opaque pixel; a cleared bit (`0`) marks a transparent cutout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextureMask<'a> {
    bits: &'a [u8],
    width: u16,
    height: u16,
    stride_bytes: usize,
}

impl<'a> TextureMask<'a> {
    /// Creates a mask covering `width × height` pixels.
    ///
    /// Returns `None` if `bits` is shorter than `ceil(width / 8) * height`.
    #[inline]
    pub const fn new(bits: &'a [u8], width: u16, height: u16) -> Option<Self> {
        let stride_bytes = (width as usize).div_ceil(8);
        let Some(needed) = stride_bytes.checked_mul(height as usize) else {
            return None;
        };
        if bits.len() < needed {
            return None;
        }
        Some(Self {
            bits,
            width,
            height,
            stride_bytes,
        })
    }

    /// Mask width in pixels.
    #[inline]
    pub const fn width(&self) -> u16 {
        self.width
    }

    /// Mask height in pixels.
    #[inline]
    pub const fn height(&self) -> u16 {
        self.height
    }

    /// Backing slice size in bytes.
    #[inline]
    pub const fn byte_len(&self) -> usize {
        self.bits.len()
    }

    /// Returns `true` if pixel `(x, y)` is inside bounds and marked opaque (`1`).
    #[inline]
    pub const fn is_opaque(&self, x: u16, y: u16) -> bool {
        if x >= self.width || y >= self.height {
            return false;
        }
        let byte_idx = (y as usize) * self.stride_bytes + (x as usize) / 8;
        let bit_mask = 0x80u8 >> (x % 8);
        (self.bits[byte_idx] & bit_mask) != 0
    }
}

/// A single row-major bitmap layer with an optional 1-bpp transparency mask.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextureLayer<'a> {
    pixels: &'a [Color],
    mask: Option<TextureMask<'a>>,
    width: u16,
    height: u16,
}

impl<'a> TextureLayer<'a> {
    /// Creates a bitmap layer for `width × height` pixels.
    ///
    /// Returns `None` if `pixels` is shorter than `width * height`, or if `mask`
    /// dimensions do not match `(width, height)`.
    #[inline]
    pub const fn new(
        pixels: &'a [Color],
        width: u16,
        height: u16,
        mask: Option<TextureMask<'a>>,
    ) -> Option<Self> {
        let Some(needed) = (width as usize).checked_mul(height as usize) else {
            return None;
        };
        if pixels.len() < needed {
            return None;
        }
        if let Some(m) = mask
            && (m.width != width || m.height != height)
        {
            return None;
        }
        Some(Self {
            pixels,
            mask,
            width,
            height,
        })
    }

    /// Layer width in pixels.
    #[inline]
    pub const fn width(&self) -> u16 {
        self.width
    }

    /// Layer height in pixels.
    #[inline]
    pub const fn height(&self) -> u16 {
        self.height
    }

    /// Total resource bytes referenced by this layer (pixel data + optional mask).
    #[inline]
    pub const fn byte_len(&self) -> usize {
        let mask_bytes = match self.mask {
            Some(m) => m.byte_len(),
            None => 0,
        };
        (self.width as usize) * (self.height as usize) * core::mem::size_of::<Color>() + mask_bytes
    }

    /// Samples pixel `(x, y)`, returning `None` if out of bounds, masked out, or fully transparent.
    #[inline]
    pub fn sample(&self, x: u16, y: u16) -> Option<Color> {
        if x >= self.width || y >= self.height {
            return None;
        }
        if let Some(m) = self.mask
            && !m.is_opaque(x, y)
        {
            return None;
        }
        let color = self.pixels[(y as usize) * (self.width as usize) + (x as usize)];
        (color.a > 0).then_some(color)
    }
}

/// Three-layer textured progress widget with bidirectional clipping and minimal damage tracking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextureProgress<'a> {
    under: Option<TextureLayer<'a>>,
    progress: TextureLayer<'a>,
    over: Option<TextureLayer<'a>>,
    direction: FillDirection,
    width: u16,
    height: u16,
    filled_px: u16,
}

impl<'a> TextureProgress<'a> {
    /// Creates a new textured progress indicator.
    ///
    /// Returns `None` if the dimensions are zero or if any present `under`/`over`
    /// layer does not match `progress`'s dimensions.
    pub const fn new(
        under: Option<TextureLayer<'a>>,
        progress: TextureLayer<'a>,
        over: Option<TextureLayer<'a>>,
        direction: FillDirection,
    ) -> Option<Self> {
        let width = progress.width;
        let height = progress.height;
        if width == 0 || height == 0 {
            return None;
        }
        if let Some(u) = under
            && (u.width != width || u.height != height)
        {
            return None;
        }
        if let Some(o) = over
            && (o.width != width || o.height != height)
        {
            return None;
        }
        Some(Self {
            under,
            progress,
            over,
            direction,
            width,
            height,
            filled_px: 0,
        })
    }

    /// Widget width in pixels.
    #[inline]
    pub const fn width(&self) -> u16 {
        self.width
    }

    /// Widget height in pixels.
    #[inline]
    pub const fn height(&self) -> u16 {
        self.height
    }

    /// Active fill direction.
    #[inline]
    pub const fn direction(&self) -> FillDirection {
        self.direction
    }

    /// Currently committed fill length in pixels along the active axis.
    #[inline]
    pub const fn filled_px(&self) -> u16 {
        self.filled_px
    }

    /// Full bounding rectangle when anchored at `origin`.
    #[inline]
    pub const fn bounds(&self, origin: (i32, i32)) -> IRect {
        IRect::new(origin.0, origin.1, self.width as i32, self.height as i32)
    }

    /// Total static resource bytes across `under`, `progress`, and `over` (including masks).
    #[inline]
    pub const fn resource_bytes(&self) -> usize {
        let under_b = match self.under {
            Some(u) => u.byte_len(),
            None => 0,
        };
        let over_b = match self.over {
            Some(o) => o.byte_len(),
            None => 0,
        };
        under_b + self.progress.byte_len() + over_b
    }

    /// Length of the active fill axis in pixels.
    #[inline]
    pub const fn axis_len(&self) -> u16 {
        match self.direction {
            FillDirection::LeftToRight | FillDirection::RightToLeft => self.width,
            FillDirection::TopToBottom | FillDirection::BottomToTop => self.height,
        }
    }

    /// Converts `(value, max)` into a quantized fill length in `0..=self.axis_len()`.
    #[inline]
    pub const fn fill_span(&self, value: u16, max: u16) -> u16 {
        if max == 0 || value == 0 {
            return 0;
        }
        let clamped = if value > max { max } else { value };
        let axis = self.axis_len() as u32;
        ((clamped as u32 * axis) / max as u32) as u16
    }

    /// Updates the progress value and returns the minimal damaged rectangle at `origin`.
    ///
    /// Returns `None` when the quantized fill length is unchanged (no commit required).
    pub fn set_value(&mut self, value: u16, max: u16, origin: (i32, i32)) -> Option<IRect> {
        let new_px = self.fill_span(value, max);
        let old_px = self.filled_px;
        if new_px == old_px {
            return None;
        }
        let lo = old_px.min(new_px) as i32;
        let hi = old_px.max(new_px) as i32;
        let span = hi - lo;
        self.filled_px = new_px;

        let damage = match self.direction {
            FillDirection::LeftToRight => {
                IRect::new(origin.0 + lo, origin.1, span, self.height as i32)
            }
            FillDirection::RightToLeft => IRect::new(
                origin.0 + self.width as i32 - hi,
                origin.1,
                span,
                self.height as i32,
            ),
            FillDirection::TopToBottom => {
                IRect::new(origin.0, origin.1 + lo, self.width as i32, span)
            }
            FillDirection::BottomToTop => IRect::new(
                origin.0,
                origin.1 + self.height as i32 - hi,
                self.width as i32,
                span,
            ),
        };
        Some(damage)
    }

    #[inline]
    fn is_in_fill(&self, lx: u16, ly: u16) -> bool {
        let f = self.filled_px;
        match self.direction {
            FillDirection::LeftToRight => lx < f,
            FillDirection::RightToLeft => lx >= self.width.saturating_sub(f),
            FillDirection::TopToBottom => ly < f,
            FillDirection::BottomToTop => ly >= self.height.saturating_sub(f),
        }
    }

    /// Replays `under` -> clipped `progress` -> `over` inside `bounds(origin) ∩ clip`.
    ///
    /// Pixels that are transparent across all active layers are left untouched so
    /// transparent cutouts never leak color. Fixed `over` decoration is always drawn last.
    pub fn draw<C: Canvas>(&self, canvas: &mut C, origin: (i32, i32), clip: IRect) {
        let target = self
            .bounds(origin)
            .intersect(clip)
            .intersect(canvas.clip_rect());
        if target.is_empty() {
            return;
        }
        for py in target.y0..target.y1 {
            let ly = (py - origin.1) as u16;
            for px in target.x0..target.x1 {
                let lx = (px - origin.0) as u16;

                if let Some(u) = self.under
                    && let Some(c) = u.sample(lx, ly)
                {
                    canvas.blend_pixel(px, py, c, c.a);
                }
                if self.is_in_fill(lx, ly)
                    && let Some(c) = self.progress.sample(lx, ly)
                {
                    canvas.blend_pixel(px, py, c, c.a);
                }
                if let Some(o) = self.over
                    && let Some(c) = o.sample(lx, ly)
                {
                    canvas.blend_pixel(px, py, c, c.a);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pixel::Xrgb8888;
    use crate::surface::StripBuffer;

    const W: usize = 8;
    const H: usize = 4;
    const N: usize = W * H;

    const BG: Color = Color::rgb(10, 20, 30);
    const UNDER: Color = Color::rgb(40, 40, 40);
    const FILL: Color = Color::rgb(0, 220, 80);
    const OVER: Color = Color::rgb(255, 255, 255);

    fn solid_colors(c: Color) -> [Color; N] {
        [c; N]
    }

    #[test]
    fn empty_full_reverse_and_jump_with_damage_area() {
        let under_px = solid_colors(UNDER);
        let fill_px = solid_colors(FILL);
        let over_px = solid_colors(OVER);
        // Row 0 has a decorative white bar on cols 2..6; rows 1..4 are transparent in `over`.
        let mut over_mask_bits = [0u8; H];
        over_mask_bits[0] = 0b0011_1100;
        let over_mask = TextureMask::new(&over_mask_bits, W as u16, H as u16).unwrap();

        let under = TextureLayer::new(&under_px, W as u16, H as u16, None).unwrap();
        let progress = TextureLayer::new(&fill_px, W as u16, H as u16, None).unwrap();
        let over = TextureLayer::new(&over_px, W as u16, H as u16, Some(over_mask)).unwrap();

        let mut bar = TextureProgress::new(
            Some(under),
            progress,
            Some(over),
            FillDirection::LeftToRight,
        )
        .unwrap();

        // Resource bytes reported accurately without per-percentage frames.
        assert_eq!(
            bar.resource_bytes(),
            N * core::mem::size_of::<Color>() * 3 + over_mask_bits.len()
        );

        let origin = (2, 1);
        let full = bar.bounds(origin);

        // Same value (0 -> 0): no commit / zero damage.
        assert_eq!(bar.set_value(0, 100, origin), None);

        // Jump 0 -> 50% (4 px wide, height 4 => damage area 16 px).
        let d1 = bar.set_value(50, 100, origin).unwrap();
        assert_eq!(d1, IRect::new(2, 1, 4, 4));
        assert_eq!(d1.width() * d1.height(), 16);

        // Same quantized value (50 -> 50): no commit.
        assert_eq!(bar.set_value(50, 100, origin), None);

        // Jump 50% -> 100% (4 px wide => damage area 16 px).
        let d2 = bar.set_value(100, 100, origin).unwrap();
        assert_eq!(d2, IRect::new(6, 1, 4, 4));

        // Reverse 100% -> 25% (6 px wide => damage area 24 px).
        let d3 = bar.set_value(25, 100, origin).unwrap();
        assert_eq!(d3, IRect::new(4, 1, 6, 4));
        assert_eq!(d3.width() * d3.height(), 24);

        // Draw onto buffer and verify fixed `over` decoration & fill state.
        let mut buf = [Xrgb8888::default(); 12 * 8];
        let mut strip = StripBuffer::new(IRect::new(0, 0, 12, 8), &mut buf).unwrap();
        strip.clear(BG);
        bar.draw(&mut strip, origin, full);

        let get = |x: i32, y: i32| strip.pixels()[(y as usize) * 12 + (x as usize)];
        // Decorative `over` pixels stay white even inside filled region.
        assert_eq!(get(origin.0 + 2, origin.1), OVER.to_xrgb8888());
        assert_eq!(get(origin.0 + 5, origin.1), OVER.to_xrgb8888());
        // Row 1 cols 0..2 filled, cols 2..8 under.
        assert_eq!(get(origin.0, origin.1 + 1), FILL.to_xrgb8888());
        assert_eq!(get(origin.0 + 1, origin.1 + 1), FILL.to_xrgb8888());
        assert_eq!(get(origin.0 + 2, origin.1 + 1), UNDER.to_xrgb8888());
    }

    #[test]
    fn transparent_cutout_never_leaks_color() {
        let fill_px = solid_colors(FILL);
        // Only right half is opaque; left half is a transparent cutout in ALL layers.
        let mask_bits = [0b0000_1111u8; H];
        let mask = TextureMask::new(&mask_bits, W as u16, H as u16).unwrap();
        let progress = TextureLayer::new(&fill_px, W as u16, H as u16, Some(mask)).unwrap();

        let mut bar = TextureProgress::new(None, progress, None, FillDirection::LeftToRight).unwrap();
        let origin = (0, 0);
        let d = bar.set_value(100, 100, origin).unwrap();
        assert_eq!(d, IRect::new(0, 0, W as i32, H as i32));

        let mut buf = [Xrgb8888::default(); N];
        let mut strip = StripBuffer::new(IRect::new(0, 0, W as i32, H as i32), &mut buf).unwrap();
        strip.clear(BG);
        bar.draw(&mut strip, origin, d);

        for y in 0..H {
            for x in 0..W {
                let expected = if x >= 4 {
                    FILL.to_xrgb8888()
                } else {
                    BG.to_xrgb8888()
                };
                assert_eq!(strip.pixels()[y * W + x], expected, "pixel ({x},{y})");
            }
        }
    }

    #[test]
    fn bidirectional_right_to_left_and_bottom_to_top() {
        let fill_px = solid_colors(FILL);
        let progress = TextureLayer::new(&fill_px, W as u16, H as u16, None).unwrap();

        let mut rtl = TextureProgress::new(None, progress, None, FillDirection::RightToLeft).unwrap();
        let d_rtl = rtl.set_value(25, 100, (10, 5)).unwrap();
        // 25% of width 8 = 2 px on the right edge: x in [16, 18).
        assert_eq!(d_rtl, IRect::new(16, 5, 2, 4));
        assert_eq!(rtl.set_value(25, 100, (10, 5)), None);

        let mut btt = TextureProgress::new(None, progress, None, FillDirection::BottomToTop).unwrap();
        let d_btt = btt.set_value(50, 100, (10, 5)).unwrap();
        // 50% of height 4 = 2 px on the bottom edge: y in [7, 9).
        assert_eq!(d_btt, IRect::new(10, 7, 8, 2));
        assert_eq!(btt.set_value(50, 100, (10, 5)), None);
    }
}
