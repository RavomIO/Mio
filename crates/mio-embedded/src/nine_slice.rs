//! Nine-slice (9-patch) border and stretchable panel skin renderer.
//!
//! Renders variable-sized panels from a small source bitmap by preserving the four corners
//! at 1:1 pixel scale, stretching the four edges along one axis, and stretching, tiling,
//! or skipping (transparent) the center region.
//!
//! Strictly `#![no_std]`, zero-heap, and pure integer arithmetic.

use crate::IRect;
use crate::pixel::Color;
use crate::surface::Canvas;

/// Fixed corner/edge insets of a nine-slice source bitmap in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct NineSliceInsets {
    pub left: u16,
    pub top: u16,
    pub right: u16,
    pub bottom: u16,
}

impl NineSliceInsets {
    /// Creates insets from `(left, top, right, bottom)` pixel widths.
    #[inline]
    pub const fn new(left: u16, top: u16, right: u16, bottom: u16) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    /// Creates uniform insets on all four sides.
    #[inline]
    pub const fn all(inset: u16) -> Self {
        Self {
            left: inset,
            top: inset,
            right: inset,
            bottom: inset,
        }
    }
}

/// Fill mode for the center rectangle of a nine-slice panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum NineSliceCenter {
    /// Stretch the source center region to fill the destination center.
    #[default]
    Stretch,
    /// Tile (repeat) the source center region without scaling.
    Tile,
    /// Leave the center region transparent (do not draw center pixels).
    Transparent,
}

/// A borrowed nine-slice bitmap skin that can be drawn at any destination rectangle.
#[derive(Debug, Clone, Copy)]
pub struct NineSlice<'a> {
    width: usize,
    height: usize,
    pixels: &'a [Color],
    insets: NineSliceInsets,
    center: NineSliceCenter,
}

impl<'a> NineSlice<'a> {
    /// Creates a new nine-slice skin with default [`NineSliceCenter::Stretch`] center fill.
    #[inline]
    pub const fn new(
        width: usize,
        height: usize,
        pixels: &'a [Color],
        insets: NineSliceInsets,
    ) -> Self {
        Self {
            width,
            height,
            pixels,
            insets,
            center: NineSliceCenter::Stretch,
        }
    }

    /// Overrides the center fill mode.
    #[inline]
    pub const fn with_center(mut self, center: NineSliceCenter) -> Self {
        self.center = center;
        self
    }

    /// Draws this nine-slice skin into `dst`, clipped to `canvas.clip_rect()`.
    ///
    /// - Corners remain 1:1 with the source bitmap whenever `dst` is at least as large as
    ///   the sum of opposing insets.
    /// - When `dst` is smaller than the inset sum (including odd dimensions), insets are
    ///   deterministically clamped with zero gaps or seams.
    /// - Partial clipping produces the exact same pixels as full rendering restricted to
    ///   the clip rectangle.
    pub fn draw(&self, canvas: &mut impl Canvas, dst: IRect) {
        if self.width == 0 || self.height == 0 {
            return;
        }
        let Some(expected) = self.width.checked_mul(self.height) else {
            return;
        };
        if self.pixels.len() < expected {
            return;
        }
        let (Ok(src_w), Ok(src_h)) = (i32::try_from(self.width), i32::try_from(self.height)) else {
            return;
        };

        let target = dst.intersect(canvas.clip_rect());
        if target.is_empty() {
            return;
        }

        let dst_w = dst.width();
        let dst_h = dst.height();
        let x_axis = AxisSpan::new(dst_w, src_w, self.insets.left as i32, self.insets.right as i32);
        let y_axis = AxisSpan::new(dst_h, src_h, self.insets.top as i32, self.insets.bottom as i32);
        let tile = self.center == NineSliceCenter::Tile;

        for py in target.y0..target.y1 {
            let ly = py - dst.y0;
            let in_mid_y = y_axis.in_middle(ly);
            let sy = y_axis.map(ly, tile);
            let row_base = (sy as usize) * self.width;

            for px in target.x0..target.x1 {
                let lx = px - dst.x0;
                if x_axis.in_middle(lx) && in_mid_y && self.center == NineSliceCenter::Transparent {
                    continue;
                }
                let sx = x_axis.map(lx, tile);
                let color = self.pixels[row_base + sx as usize];
                if color.a == 0 {
                    continue;
                }
                if color.a == u8::MAX {
                    canvas.set_pixel(px, py, color);
                } else {
                    canvas.blend_pixel(px, py, color, color.a);
                }
            }
        }
    }
}

/// Precomputed source/destination slice spans along a single axis.
#[derive(Clone, Copy)]
struct AxisSpan {
    dst_len: i32,
    dst_start: i32,
    dst_end: i32,
    src_len: i32,
    src_start: i32,
    src_end: i32,
}

impl AxisSpan {
    #[inline]
    const fn new(dst_len: i32, src_len: i32, start: i32, end: i32) -> Self {
        let (src_start, src_end) = clamp_pair_to_len(start, end, src_len);
        let (dst_start, dst_end) = resolve_axis(dst_len, src_start, src_end);
        Self {
            dst_len,
            dst_start,
            dst_end,
            src_len,
            src_start,
            src_end,
        }
    }

    #[inline]
    const fn in_middle(self, local: i32) -> bool {
        local >= self.dst_start && local < self.dst_len - self.dst_end
    }

    /// Maps a local destination coordinate in `0..dst_len` to a source coordinate in `0..src_len`.
    #[inline]
    const fn map(self, local: i32, tile: bool) -> i32 {
        if local < self.dst_start {
            return if local < self.src_len {
                local
            } else {
                self.src_len - 1
            };
        }
        if local >= self.dst_len - self.dst_end {
            let offset = local - (self.dst_len - self.dst_end);
            let mapped = self.src_len - self.dst_end + offset;
            return if mapped < self.src_len {
                mapped
            } else {
                self.src_len - 1
            };
        }
        let mid_src_len = self.src_len - self.src_start - self.src_end;
        if mid_src_len <= 0 {
            return if self.src_start < self.src_len {
                self.src_start
            } else {
                self.src_len - 1
            };
        }
        let mid_dst = local - self.dst_start;
        if tile {
            self.src_start + (mid_dst % mid_src_len)
        } else {
            let mid_dst_len = self.dst_len - self.dst_start - self.dst_end;
            if mid_dst_len <= 0 {
                self.src_start
            } else {
                self.src_start
                    + ((mid_dst as i64) * (mid_src_len as i64) / (mid_dst_len as i64)) as i32
            }
        }
    }
}

/// Ensures `start + end <= len` while preserving the ratio when clamping.
#[inline]
const fn clamp_pair_to_len(start: i32, end: i32, len: i32) -> (i32, i32) {
    let s = if start < 0 { 0 } else { start };
    let e = if end < 0 { 0 } else { end };
    let sum = s.saturating_add(e);
    if sum <= len || sum == 0 {
        (s, e)
    } else {
        let clamped_s = ((s as i64) * (len as i64) / (sum as i64)) as i32;
        (clamped_s, len - clamped_s)
    }
}

/// Resolves destination `(start, end)` insets so `start + end <= dst_len`.
#[inline]
const fn resolve_axis(dst_len: i32, src_start: i32, src_end: i32) -> (i32, i32) {
    let sum = src_start.saturating_add(src_end);
    if dst_len >= sum || sum == 0 {
        (src_start, src_end)
    } else {
        let start = ((src_start as i64) * (dst_len as i64) / (sum as i64)) as i32;
        (start, dst_len - start)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pixel::{Pixel, Xrgb8888};
    use crate::surface::StripBuffer;

    /// Builds a 4x4 source bitmap where each region has a distinct color.
    fn make_4x4_skin() -> [Color; 16] {
        let c = Color::rgb(255, 0, 0); // corners: red
        let h = Color::rgb(0, 255, 0); // horizontal edges: green
        let v = Color::rgb(0, 0, 255); // vertical edges: blue
        let m = Color::rgb(255, 255, 0); // center: yellow
        [
            c, h, h, c,
            v, m, m, v,
            v, m, m, v,
            c, h, h, c,
        ]
    }

    fn px_at(buf: &[Xrgb8888], w: usize, x: usize, y: usize) -> Color {
        let raw = buf[y * w + x].0;
        Color::rgb(((raw >> 16) & 0xff) as u8, ((raw >> 8) & 0xff) as u8, (raw & 0xff) as u8)
    }

    #[test]
    fn corners_preserved_and_edges_seamless() {
        let skin_pixels = make_4x4_skin();
        let skin = NineSlice::new(4, 4, &skin_pixels, NineSliceInsets::all(1));
        let mut buf = [Xrgb8888::from_color(Color::BLACK); 8 * 6];
        let mut canvas = StripBuffer::new(IRect::new(0, 0, 8, 6), &mut buf).unwrap();
        skin.draw(&mut canvas, IRect::new(0, 0, 8, 6));

        let red = Color::rgb(255, 0, 0);
        let green = Color::rgb(0, 255, 0);
        let blue = Color::rgb(0, 0, 255);
        let yellow = Color::rgb(255, 255, 0);

        // Corners stay red.
        assert_eq!(px_at(&buf, 8, 0, 0), red);
        assert_eq!(px_at(&buf, 8, 7, 0), red);
        assert_eq!(px_at(&buf, 8, 0, 5), red);
        assert_eq!(px_at(&buf, 8, 7, 5), red);

        // Top and bottom edges are green with no seams.
        for x in 1..7 {
            assert_eq!(px_at(&buf, 8, x, 0), green);
            assert_eq!(px_at(&buf, 8, x, 5), green);
        }

        // Left and right edges are blue with no seams.
        for y in 1..5 {
            assert_eq!(px_at(&buf, 8, 0, y), blue);
            assert_eq!(px_at(&buf, 8, 7, y), blue);
        }

        // Center is yellow.
        for y in 1..5 {
            for x in 1..7 {
                assert_eq!(px_at(&buf, 8, x, y), yellow);
            }
        }
    }

    #[test]
    fn transparent_center_leaves_background() {
        let skin_pixels = make_4x4_skin();
        let skin = NineSlice::new(4, 4, &skin_pixels, NineSliceInsets::all(1))
            .with_center(NineSliceCenter::Transparent);
        let bg = Color::rgb(10, 20, 30);
        let mut buf = [Xrgb8888::from_color(bg); 6 * 5];
        let mut canvas = StripBuffer::new(IRect::new(0, 0, 6, 5), &mut buf).unwrap();
        skin.draw(&mut canvas, IRect::new(0, 0, 6, 5));

        for y in 1..4 {
            for x in 1..5 {
                assert_eq!(px_at(&buf, 6, x, y), bg);
            }
        }
        assert_eq!(px_at(&buf, 6, 0, 0), Color::rgb(255, 0, 0));
    }

    #[test]
    fn tiled_center_repeats_pattern() {
        let a = Color::rgb(100, 0, 0);
        let b = Color::rgb(0, 100, 0);
        let k = Color::rgb(255, 255, 255);
        // 4x3 skin with 1px border and 2x1 alternating center [a, b]
        let skin_pixels = [
            k, k, k, k,
            k, a, b, k,
            k, k, k, k,
        ];
        let skin = NineSlice::new(4, 3, &skin_pixels, NineSliceInsets::all(1))
            .with_center(NineSliceCenter::Tile);
        let mut buf = [Xrgb8888::from_color(Color::BLACK); 7 * 4];
        let mut canvas = StripBuffer::new(IRect::new(0, 0, 7, 4), &mut buf).unwrap();
        skin.draw(&mut canvas, IRect::new(0, 0, 7, 4));

        // Center x in 1..6 repeats a, b, a, b, a
        assert_eq!(px_at(&buf, 7, 1, 1), a);
        assert_eq!(px_at(&buf, 7, 2, 1), b);
        assert_eq!(px_at(&buf, 7, 3, 1), a);
        assert_eq!(px_at(&buf, 7, 4, 1), b);
        assert_eq!(px_at(&buf, 7, 5, 1), a);
    }

    #[test]
    fn smaller_than_insets_and_odd_sizes_are_deterministic() {
        let skin_pixels = make_4x4_skin();
        let skin = NineSlice::new(4, 4, &skin_pixels, NineSliceInsets::all(2));
        // dst is 3x3, smaller than left+right (4) and top+bottom (4)
        let mut buf = [Xrgb8888::from_color(Color::BLACK); 3 * 3];
        let mut canvas = StripBuffer::new(IRect::new(0, 0, 3, 3), &mut buf).unwrap();
        skin.draw(&mut canvas, IRect::new(0, 0, 3, 3));

        // Every pixel must be populated (no black seam/gap left behind).
        for y in 0..3 {
            for x in 0..3 {
                assert_ne!(px_at(&buf, 3, x, y), Color::BLACK);
            }
        }
    }

    #[test]
    fn partial_clip_matches_full_render() {
        let skin_pixels = make_4x4_skin();
        let skin = NineSlice::new(4, 4, &skin_pixels, NineSliceInsets::all(1));
        let dst = IRect::new(0, 0, 9, 7);

        let mut full = [Xrgb8888::from_color(Color::BLACK); 9 * 7];
        {
            let mut canvas = StripBuffer::new(dst, &mut full).unwrap();
            skin.draw(&mut canvas, dst);
        }

        let clip = IRect::new(2, 1, 5, 4);
        let mut partial = [Xrgb8888::from_color(Color::BLACK); 5 * 4];
        {
            let mut canvas = StripBuffer::new(clip, &mut partial).unwrap();
            skin.draw(&mut canvas, dst);
        }

        for y in 0..4 {
            for x in 0..5 {
                assert_eq!(
                    px_at(&partial, 5, x, y),
                    px_at(&full, 9, x + 2, y + 1),
                    "mismatch at ({x}, {y})"
                );
            }
        }
    }
}
