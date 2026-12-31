//! `#![no_std]` zero-heap `DrawTarget`-style adapter for [`Canvas`].
//!
//! Maps `embedded-graphics`-style drawing calls (`draw_iter`, `fill_contiguous`,
//! `fill_solid`, `clear`) directly onto a [`Canvas`] strip or monochrome page
//! without allocating a full-screen intermediate buffer.
//!
//! # Coordinate & Clipping Model
//!
//! - [`CanvasTarget::bounding_box`] reports the full logical screen bounds
//!   `(0, 0)..(width, height)` so third-party [`Drawable`] primitives can lay
//!   out in full-screen coordinates.
//! - Actual writes are clipped to [`Canvas::clip_rect`], including empty clips
//!   and negative primitive coordinates.
//!
//! # Transparency Convention
//!
//! - `color.a == 0` is treated as fully transparent and skipped in `draw_iter`,
//!   `fill_contiguous`, and `fill_solid`.
//! - `0 < color.a < 255` delegates to [`Canvas::blend_pixel`].
//! - `color.a == 255` writes opaque pixels via [`Canvas::set_pixel`] or the
//!   batch [`Canvas::fill_rect`] path.

use core::convert::Infallible;

use crate::IRect;
use crate::pixel::Color;
use crate::surface::Canvas;

/// Signed integer 2D point in full-screen coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DrawPoint {
    pub x: i32,
    pub y: i32,
}

impl DrawPoint {
    #[inline]
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

/// Unsigned 2D size in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DrawSize {
    pub width: u32,
    pub height: u32,
}

impl DrawSize {
    #[inline]
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }

    #[inline]
    pub const fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }
}

/// Rectangular area in full-screen coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DrawArea {
    pub top_left: DrawPoint,
    pub size: DrawSize,
}

impl DrawArea {
    #[inline]
    pub const fn new(top_left: DrawPoint, size: DrawSize) -> Self {
        Self { top_left, size }
    }

    /// Converts this area to an [`IRect`], clamping width/height to `i32::MAX`
    /// and using saturating addition for negative or large coordinates.
    #[inline]
    pub const fn to_irect(self) -> IRect {
        let w = if self.size.width > i32::MAX as u32 {
            i32::MAX
        } else {
            self.size.width as i32
        };
        let h = if self.size.height > i32::MAX as u32 {
            i32::MAX
        } else {
            self.size.height as i32
        };
        IRect::new(self.top_left.x, self.top_left.y, w, h)
    }

    #[inline]
    pub const fn is_empty(self) -> bool {
        self.size.is_empty()
    }
}

/// `embedded-graphics`-compatible drawing target trait.
pub trait CanvasDrawTarget {
    type Color: Copy;
    type Error;

    /// Full logical bounds of the target.
    fn bounding_box(&self) -> DrawArea;

    /// Sparse pixel write path.
    fn draw_iter<I>(&mut self, pixels: I) -> Result<(), Self::Error>
    where
        I: IntoIterator<Item = (DrawPoint, Self::Color)>;

    /// Contiguous row-major fill path over `area`.
    fn fill_contiguous<I>(&mut self, area: &DrawArea, colors: I) -> Result<(), Self::Error>
    where
        I: IntoIterator<Item = Self::Color>,
    {
        if area.is_empty() {
            return Ok(());
        }
        let mut iter = colors.into_iter();
        let w = area.size.width;
        let h = area.size.height;
        let mut batch = ContiguousIter {
            iter: &mut iter,
            x0: area.top_left.x,
            y0: area.top_left.y,
            w,
            h,
            col: 0,
            row: 0,
        };
        self.draw_iter(&mut batch)
    }

    /// Solid-color rectangular fill path.
    fn fill_solid(&mut self, area: &DrawArea, color: Self::Color) -> Result<(), Self::Error> {
        if area.is_empty() {
            return Ok(());
        }
        let total = (area.size.width as u64).saturating_mul(area.size.height as u64);
        self.fill_contiguous(area, core::iter::repeat_n(color, total as usize))
    }

    /// Clears the active backing region with `color`.
    fn clear(&mut self, color: Self::Color) -> Result<(), Self::Error> {
        let bb = self.bounding_box();
        self.fill_solid(&bb, color)
    }
}

struct ContiguousIter<'a, I> {
    iter: &'a mut I,
    x0: i32,
    y0: i32,
    w: u32,
    h: u32,
    col: u32,
    row: u32,
}

impl<I, C> Iterator for ContiguousIter<'_, I>
where
    I: Iterator<Item = C>,
{
    type Item = (DrawPoint, C);

    fn next(&mut self) -> Option<Self::Item> {
        if self.row >= self.h || self.w == 0 {
            return None;
        }
        let color = self.iter.next()?;
        let x = self.x0.saturating_add(self.col.min(i32::MAX as u32) as i32);
        let y = self.y0.saturating_add(self.row.min(i32::MAX as u32) as i32);
        self.col += 1;
        if self.col >= self.w {
            self.col = 0;
            self.row += 1;
        }
        Some((DrawPoint::new(x, y), color))
    }
}

/// Trait implemented by third-party primitives that can render into a [`CanvasDrawTarget`].
pub trait Drawable {
    type Color: Copy;
    type Output;

    fn draw<D>(&self, target: &mut D) -> Result<Self::Output, D::Error>
    where
        D: CanvasDrawTarget<Color = Self::Color>;
}

/// Zero-heap adapter exposing a [`Canvas`] strip or monochrome page as a [`CanvasDrawTarget`].
pub struct CanvasTarget<'a, C: Canvas> {
    canvas: &'a mut C,
    screen_size: DrawSize,
}

impl<'a, C: Canvas> CanvasTarget<'a, C> {
    /// Wraps a [`Canvas`] with the full logical screen dimensions.
    #[inline]
    pub fn new(canvas: &'a mut C, screen_width: u32, screen_height: u32) -> Self {
        Self {
            canvas,
            screen_size: DrawSize::new(screen_width, screen_height),
        }
    }

    /// Returns the actual backing clip rectangle of the underlying [`Canvas`].
    #[inline]
    pub fn clip_rect(&self) -> IRect {
        self.canvas.clip_rect()
    }

    /// Borrows the underlying [`Canvas`].
    #[inline]
    pub fn canvas(&self) -> &C {
        self.canvas
    }

    /// Mutably borrows the underlying [`Canvas`].
    #[inline]
    pub fn canvas_mut(&mut self) -> &mut C {
        self.canvas
    }

    #[inline]
    fn write_pixel(&mut self, x: i32, y: i32, color: Color) {
        if color.a == 0 {
            return;
        }
        if color.a == 255 {
            self.canvas.set_pixel(x, y, color);
        } else {
            self.canvas.blend_pixel(x, y, color, color.a);
        }
    }
}

impl<C: Canvas> CanvasDrawTarget for CanvasTarget<'_, C> {
    type Color = Color;
    type Error = Infallible;

    #[inline]
    fn bounding_box(&self) -> DrawArea {
        DrawArea::new(DrawPoint::new(0, 0), self.screen_size)
    }

    fn draw_iter<I>(&mut self, pixels: I) -> Result<(), Self::Error>
    where
        I: IntoIterator<Item = (DrawPoint, Self::Color)>,
    {
        let clip = self.canvas.clip_rect();
        if clip.is_empty() {
            return Ok(());
        }
        for (pt, color) in pixels {
            if color.a == 0 {
                continue;
            }
            if pt.x >= clip.x0 && pt.x < clip.x1 && pt.y >= clip.y0 && pt.y < clip.y1 {
                self.write_pixel(pt.x, pt.y, color);
            }
        }
        Ok(())
    }

    fn fill_contiguous<I>(&mut self, area: &DrawArea, colors: I) -> Result<(), Self::Error>
    where
        I: IntoIterator<Item = Self::Color>,
    {
        let clip = self.canvas.clip_rect();
        let area_rect = area.to_irect();
        let visible = area_rect.intersect(clip);
        if visible.is_empty() {
            return Ok(());
        }

        let mut iter = colors.into_iter();
        let y0 = area.top_left.y;
        let x0 = area.top_left.x;
        let w = area.size.width;
        let h = area.size.height;

        for row in 0..h {
            let py = y0.saturating_add(row.min(i32::MAX as u32) as i32);
            if py >= visible.y1 {
                break;
            }
            let in_y = py >= visible.y0;
            for col in 0..w {
                let Some(color) = iter.next() else {
                    return Ok(());
                };
                if in_y && color.a != 0 {
                    let px = x0.saturating_add(col.min(i32::MAX as u32) as i32);
                    if px >= visible.x0 && px < visible.x1 {
                        self.write_pixel(px, py, color);
                    }
                }
            }
        }
        Ok(())
    }

    fn fill_solid(&mut self, area: &DrawArea, color: Self::Color) -> Result<(), Self::Error> {
        if color.a == 0 {
            return Ok(());
        }
        let clipped = area.to_irect().intersect(self.canvas.clip_rect());
        if clipped.is_empty() {
            return Ok(());
        }
        if color.a == 255 {
            self.canvas.fill_rect(clipped, color);
        } else {
            for py in clipped.y0..clipped.y1 {
                for px in clipped.x0..clipped.x1 {
                    self.canvas.blend_pixel(px, py, color, color.a);
                }
            }
        }
        Ok(())
    }

    fn clear(&mut self, color: Self::Color) -> Result<(), Self::Error> {
        self.canvas.clear(color);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pixel::Rgb565;
    use crate::surface::{MonoPageBuffer, StripBuffer};

    struct CountingCanvas {
        clip: IRect,
        set_pixel_calls: usize,
        blend_pixel_calls: usize,
        fill_rect_calls: usize,
        last_fill_rect: Option<IRect>,
    }

    impl CountingCanvas {
        fn new(clip: IRect) -> Self {
            Self {
                clip,
                set_pixel_calls: 0,
                blend_pixel_calls: 0,
                fill_rect_calls: 0,
                last_fill_rect: None,
            }
        }
    }

    impl Canvas for CountingCanvas {
        fn clip_rect(&self) -> IRect {
            self.clip
        }

        fn clear(&mut self, _color: Color) {}

        fn set_pixel(&mut self, _x: i32, _y: i32, _color: Color) {
            self.set_pixel_calls += 1;
        }

        fn blend_pixel(&mut self, _x: i32, _y: i32, _fg: Color, _alpha: u8) {
            self.blend_pixel_calls += 1;
        }

        fn fill_rect(&mut self, rect: IRect, _color: Color) {
            self.fill_rect_calls += 1;
            self.last_fill_rect = Some(rect);
        }
    }

    struct CrossPrimitive {
        origin: DrawPoint,
        color: Color,
    }

    impl Drawable for CrossPrimitive {
        type Color = Color;
        type Output = ();

        fn draw<D>(&self, target: &mut D) -> Result<(), D::Error>
        where
            D: CanvasDrawTarget<Color = Color>,
        {
            target.fill_solid(
                &DrawArea::new(
                    DrawPoint::new(self.origin.x, self.origin.y + 4),
                    DrawSize::new(12, 3),
                ),
                self.color,
            )?;
            target.draw_iter([
                (DrawPoint::new(self.origin.x + 5, self.origin.y), self.color),
                (
                    DrawPoint::new(self.origin.x + 5, self.origin.y + 1),
                    self.color,
                ),
                (
                    DrawPoint::new(self.origin.x + 5, self.origin.y + 9),
                    self.color,
                ),
            ])?;
            Ok(())
        }
    }

    #[test]
    fn solid_path_uses_batch_fill_rect_and_clips_to_strip() {
        let mut canvas = CountingCanvas::new(IRect::new(0, 8, 32, 8));
        let mut target = CanvasTarget::new(&mut canvas, 32, 32);

        assert_eq!(
            target.bounding_box(),
            DrawArea::new(DrawPoint::new(0, 0), DrawSize::new(32, 32))
        );

        target
            .fill_solid(
                &DrawArea::new(DrawPoint::new(-4, 4), DrawSize::new(12, 8)),
                Color::rgb(255, 0, 0),
            )
            .unwrap();

        assert_eq!(canvas.fill_rect_calls, 1);
        assert_eq!(canvas.set_pixel_calls, 0);
        assert_eq!(canvas.last_fill_rect, Some(IRect::new(0, 8, 8, 4)));
    }

    #[test]
    fn empty_clip_short_circuits_all_paths() {
        let mut canvas = CountingCanvas::new(IRect::EMPTY);
        let mut target = CanvasTarget::new(&mut canvas, 32, 32);

        target
            .fill_solid(
                &DrawArea::new(DrawPoint::new(0, 0), DrawSize::new(10, 10)),
                Color::WHITE,
            )
            .unwrap();
        target
            .fill_contiguous(
                &DrawArea::new(DrawPoint::new(0, 0), DrawSize::new(4, 4)),
                core::iter::repeat(Color::WHITE),
            )
            .unwrap();
        target
            .draw_iter([(DrawPoint::new(1, 1), Color::WHITE)])
            .unwrap();

        assert_eq!(canvas.fill_rect_calls, 0);
        assert_eq!(canvas.set_pixel_calls, 0);
        assert_eq!(canvas.blend_pixel_calls, 0);
    }

    #[test]
    fn transparent_source_is_skipped_and_translucent_blends() {
        let mut canvas = CountingCanvas::new(IRect::new(0, 0, 16, 16));
        let mut target = CanvasTarget::new(&mut canvas, 16, 16);

        target
            .fill_solid(
                &DrawArea::new(DrawPoint::new(0, 0), DrawSize::new(4, 4)),
                Color::TRANSPARENT,
            )
            .unwrap();
        target
            .fill_contiguous(
                &DrawArea::new(DrawPoint::new(0, 0), DrawSize::new(2, 2)),
                [
                    Color::TRANSPARENT,
                    Color::rgba(255, 0, 0, 128),
                    Color::WHITE,
                    Color::TRANSPARENT,
                ],
            )
            .unwrap();
        target
            .draw_iter([
                (DrawPoint::new(5, 5), Color::TRANSPARENT),
                (DrawPoint::new(6, 6), Color::rgba(0, 255, 0, 64)),
            ])
            .unwrap();

        assert_eq!(canvas.fill_rect_calls, 0);
        assert_eq!(canvas.set_pixel_calls, 1);
        assert_eq!(canvas.blend_pixel_calls, 2);
    }

    #[test]
    fn strips_match_full_screen_reference_rgb565() {
        const W: usize = 24;
        const H: usize = 24;
        const STRIP_H: usize = 6;
        let bg = Color::BLACK;
        let fg = Color::rgb(40, 200, 255);
        let prim = CrossPrimitive {
            origin: DrawPoint::new(4, 4),
            color: fg,
        };

        let mut full_buf = [Rgb565(0); W * H];
        let mut full = StripBuffer::new(IRect::new(0, 0, W as i32, H as i32), &mut full_buf).unwrap();
        full.clear(bg);
        prim.draw(&mut CanvasTarget::new(&mut full, W as u32, H as u32))
            .unwrap();

        let mut strip_buf = [Rgb565(0); W * STRIP_H];
        let mut y = 0;
        while y < H {
            let h = STRIP_H.min(H - y);
            let mut strip = StripBuffer::new(
                IRect::new(0, y as i32, W as i32, h as i32),
                &mut strip_buf[..W * h],
            )
            .unwrap();
            strip.clear(bg);
            prim.draw(&mut CanvasTarget::new(&mut strip, W as u32, H as u32))
                .unwrap();

            for row in 0..h {
                for x in 0..W {
                    let expected = full_buf[(y + row) * W + x];
                    let actual = strip_buf[row * W + x];
                    assert_eq!(actual, expected, "mismatch at ({x}, {})", y + row);
                }
            }
            y += h;
        }
    }

    #[test]
    fn mono_pages_match_cross_page_primitive() {
        const W: usize = 16;
        let fg = Color::WHITE;
        let prim = CrossPrimitive {
            origin: DrawPoint::new(2, 5),
            color: fg,
        };

        let mut page0_buf = [0u8; W];
        let mut page0 =
            MonoPageBuffer::new(0, IRect::new(0, 0, W as i32, 8), &mut page0_buf).unwrap();
        page0.clear(Color::BLACK);
        prim.draw(&mut CanvasTarget::new(&mut page0, W as u32, 16))
            .unwrap();

        let mut page1_buf = [0u8; W];
        let mut page1 =
            MonoPageBuffer::new(1, IRect::new(0, 8, W as i32, 8), &mut page1_buf).unwrap();
        page1.clear(Color::BLACK);
        prim.draw(&mut CanvasTarget::new(&mut page1, W as u32, 16))
            .unwrap();

        // Top dot at (7, 5) lands in page 0 bit 5.
        assert_ne!(page0_buf[7] & (1 << 5), 0);
        // Bottom dot at (7, 14) lands in page 1 bit 6.
        assert_ne!(page1_buf[7] & (1 << 6), 0);
        // Horizontal bar spans y = 9..12 (page 1 bits 1..4) for x = 2..14.
        for (x, &byte) in page1_buf.iter().enumerate().take(14).skip(2) {
            assert_eq!(byte & 0b0000_1110, 0b0000_1110, "page1 bar mismatch at x={x}");
        }
    }
}
