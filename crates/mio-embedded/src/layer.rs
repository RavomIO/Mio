//! Unified group-opacity offscreen compositing layer.
//!
//! Drawing multiple overlapping children with per-child alpha produces double-blending
//! in overlap regions. [`composite_layer`] renders the group into a caller-owned
//! RGBA scratch buffer ([`LayerSurface`]) and blends the flattened result onto the
//! destination [`Canvas`] once with a single unified `opacity` (`0..=255`).
//!
//! Zero heap allocation, `#![no_std]`, and bit-exact across arbitrary strip seams.

use crate::IRect;
use crate::pixel::Color;
use crate::surface::Canvas;

/// Error returned when offscreen layer compositing cannot proceed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum LayerError {
    /// Caller-provided scratch buffer has fewer [`Color`] pixels than required for the clip tile.
    BufferTooSmall {
        /// Number of [`Color`] pixels required for the clipped target region.
        required: usize,
        /// Length of the caller-provided scratch slice.
        provided: usize,
    },
}

/// Exact integer multiplication of two `0..=255` normalized factors (`round(a * b / 255)`).
#[inline]
const fn mul_u8(a: u8, b: u8) -> u8 {
    let prod = a as u32 * b as u32 + 127;
    ((prod + (prod >> 8)) >> 8) as u8
}

/// Straight-alpha Porter-Duff `source-over` compositing in pure integer arithmetic.
#[inline]
const fn source_over(dst: Color, src: Color, src_alpha: u8) -> Color {
    if src_alpha == 0 {
        return dst;
    }
    if src_alpha == 255 || dst.a == 0 {
        return Color::rgba(src.r, src.g, src.b, src_alpha);
    }
    let sa = src_alpha as u32;
    let da = dst.a as u32;
    let da_term = da * (255 - sa);
    let out_a = sa + (da_term + 127) / 255;
    if out_a == 0 {
        return Color::TRANSPARENT;
    }
    let denom = out_a * 255;
    let half = denom / 2;
    let r = (src.r as u32 * sa * 255 + dst.r as u32 * da_term + half) / denom;
    let g = (src.g as u32 * sa * 255 + dst.g as u32 * da_term + half) / denom;
    let b = (src.b as u32 * sa * 255 + dst.b as u32 * da_term + half) / denom;
    Color::rgba(r as u8, g as u8, b as u8, out_a as u8)
}

/// Caller-owned offscreen RGBA scratch surface used to flatten a transparent layer group.
pub struct LayerSurface<'a> {
    rect: IRect,
    width: usize,
    pixels: &'a mut [Color],
}

impl<'a> LayerSurface<'a> {
    /// Creates a new offscreen surface covering `rect` backed by `pixels`.
    ///
    /// Returns `None` if `rect` is empty or `pixels.len() < rect.width() * rect.height()`.
    pub fn new(rect: IRect, pixels: &'a mut [Color]) -> Option<Self> {
        if rect.is_empty() {
            return None;
        }
        let width = rect.width() as usize;
        let height = rect.height() as usize;
        let required = width.checked_mul(height)?;
        if pixels.len() < required {
            return None;
        }
        Some(Self {
            rect,
            width,
            pixels: &mut pixels[..required],
        })
    }

    /// Returns the flattened RGBA pixel slice in row-major order.
    #[inline]
    pub fn pixels(&self) -> &[Color] {
        self.pixels
    }

    #[inline]
    fn index(&self, x: i32, y: i32) -> Option<usize> {
        if !self.rect.contains(x, y) {
            return None;
        }
        let col = (x - self.rect.x0) as usize;
        let row = (y - self.rect.y0) as usize;
        row.checked_mul(self.width)?.checked_add(col)
    }
}

impl Canvas for LayerSurface<'_> {
    #[inline]
    fn clip_rect(&self) -> IRect {
        self.rect
    }

    fn clear(&mut self, color: Color) {
        self.pixels.fill(color);
    }

    #[inline]
    fn set_pixel(&mut self, x: i32, y: i32, color: Color) {
        if let Some(idx) = self.index(x, y) {
            let dst = self.pixels[idx];
            self.pixels[idx] = source_over(dst, color, color.a);
        }
    }

    #[inline]
    fn blend_pixel(&mut self, x: i32, y: i32, fg: Color, alpha: u8) {
        let eff_alpha = mul_u8(fg.a, alpha);
        if eff_alpha == 0 {
            return;
        }
        if let Some(idx) = self.index(x, y) {
            let dst = self.pixels[idx];
            self.pixels[idx] = source_over(dst, fg, eff_alpha);
        }
    }
}

/// Renders a group of overlapping primitives into caller-owned `scratch` memory and composites
/// the flattened layer onto `dst` once with unified `opacity` (`0..=255`).
///
/// The composited region is intersected with `dst.clip_rect()`, so strip-based rendering
/// automatically operates on each strip tile and produces identical pixels across seams.
///
/// Returns [`LayerError::BufferTooSmall`] if `scratch` cannot hold the clipped region.
pub fn composite_layer<C, F>(
    dst: &mut C,
    rect: IRect,
    opacity: u8,
    scratch: &mut [Color],
    mut draw: F,
) -> Result<(), LayerError>
where
    C: Canvas,
    F: FnMut(&mut LayerSurface<'_>),
{
    let target = rect.intersect(dst.clip_rect());
    if target.is_empty() || opacity == 0 {
        return Ok(());
    }
    let width = target.width() as usize;
    let height = target.height() as usize;
    let required = width
        .checked_mul(height)
        .ok_or(LayerError::BufferTooSmall {
            required: usize::MAX,
            provided: scratch.len(),
        })?;
    if scratch.len() < required {
        return Err(LayerError::BufferTooSmall {
            required,
            provided: scratch.len(),
        });
    }

    let tile = &mut scratch[..required];
    tile.fill(Color::TRANSPARENT);
    let mut layer = LayerSurface {
        rect: target,
        width,
        pixels: tile,
    };
    draw(&mut layer);

    let pixels = layer.pixels();
    for row in 0..height {
        let y = target.y0 + row as i32;
        let row_base = row * width;
        for col in 0..width {
            let src = pixels[row_base + col];
            let eff_alpha = mul_u8(src.a, opacity);
            if eff_alpha > 0 {
                let x = target.x0 + col as i32;
                dst.blend_pixel(x, y, Color::rgba(src.r, src.g, src.b, 255), eff_alpha);
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::damage::StripIter;
    use crate::font::{FONT_5X7, draw_text_line};
    use crate::pixel::Xrgb8888;
    use crate::surface::StripBuffer;

    fn draw_group(canvas: &mut LayerSurface<'_>) {
        // Two overlapping opaque blocks plus text.
        canvas.fill_rect(IRect::new(2, 2, 18, 12), Color::rgb(220, 40, 40));
        canvas.fill_rect(IRect::new(10, 6, 18, 12), Color::rgb(40, 120, 240));
        draw_text_line(&FONT_5X7, canvas, 4, 4, "HI", Color::WHITE, None);
    }

    fn render_full(opacity: u8, w: i32, h: i32) -> [Xrgb8888; 32 * 24] {
        let mut fb = [Xrgb8888::BLACK; 32 * 24];
        let mut scratch = [Color::TRANSPARENT; 32 * 24];
        let rect = IRect::new(0, 0, w, h);
        let mut dst = StripBuffer::new(rect, &mut fb[..((w * h) as usize)]).unwrap();
        dst.clear(Color::rgb(20, 20, 30));
        composite_layer(&mut dst, rect, opacity, &mut scratch, draw_group).unwrap();
        fb
    }

    #[test]
    fn group_opacity_0_50_100_and_overlap_semantics() {
        let bg = Color::rgb(20, 20, 30);
        let red = Color::rgb(220, 40, 40);
        let blue = Color::rgb(40, 120, 240);

        let fb_0 = render_full(0, 32, 24);
        assert!(fb_0.iter().all(|p| *p == bg.to_xrgb8888()));

        let fb_100 = render_full(255, 32, 24);
        // Overlap pixel (18, 12) is covered by blue on top of red (clear of "HI") -> pure blue at 100%.
        assert_eq!(fb_100[12 * 32 + 18], blue.to_xrgb8888());
        // Non-overlap red pixel (3, 3) -> pure red at 100%.
        assert_eq!(fb_100[3 * 32 + 3], red.to_xrgb8888());

        let fb_50 = render_full(128, 32, 24);
        // Group opacity blends the flattened blue directly over bg, NOT blue over red over bg.
        let expected_overlap = Color::blend_over(bg, blue, 128).to_xrgb8888();
        let expected_red = Color::blend_over(bg, red, 128).to_xrgb8888();
        assert_eq!(fb_50[12 * 32 + 18], expected_overlap);
        assert_eq!(fb_50[3 * 32 + 3], expected_red);

        // Contrast with naive per-child blending at 50% opacity (different in overlap!).
        let naive_overlap = Color::blend_over(Color::blend_over(bg, red, 128), blue, 128).to_xrgb8888();
        assert_ne!(fb_50[12 * 32 + 18], naive_overlap);
    }

    #[test]
    fn strip_seams_are_bit_exact() {
        let w = 32;
        let h = 24;
        let rect = IRect::new(0, 0, w, h);
        for opacity in [0u8, 128u8, 255u8] {
            let full = render_full(opacity, w, h);
            let mut assembled = [Xrgb8888::BLACK; 32 * 24];
            let mut strip_pixels = [Xrgb8888::BLACK; 32 * 5];
            let mut scratch = [Color::TRANSPARENT; 32 * 5];

            for strip in StripIter::by_pixel_budget(rect, strip_pixels.len()) {
                let mut dst = StripBuffer::new(strip, &mut strip_pixels).unwrap();
                dst.clear(Color::rgb(20, 20, 30));
                composite_layer(&mut dst, rect, opacity, &mut scratch, draw_group).unwrap();
                let rendered = dst.pixels();
                let sw = strip.width() as usize;
                for row in 0..(strip.height() as usize) {
                    let y = (strip.y0 as usize) + row;
                    let src_start = row * sw;
                    let dst_start = y * (w as usize) + (strip.x0 as usize);
                    assembled[dst_start..dst_start + sw]
                        .copy_from_slice(&rendered[src_start..src_start + sw]);
                }
            }

            assert_eq!(assembled, full, "seam mismatch at opacity={opacity}");
        }
    }

    #[test]
    fn reports_buffer_too_small_explicitly() {
        let rect = IRect::new(0, 0, 10, 8);
        let mut fb = [Xrgb8888::BLACK; 80];
        let mut dst = StripBuffer::new(rect, &mut fb).unwrap();
        let mut too_small = [Color::TRANSPARENT; 79];

        let err = composite_layer(&mut dst, rect, 128, &mut too_small, draw_group);
        assert_eq!(
            err,
            Err(LayerError::BufferTooSmall {
                required: 80,
                provided: 79,
            })
        );
    }
}
