//! Tileable pattern brush with `Repeat`, `Mirror`, and `Clamp` sampling modes.
//!
//! Computes integer texture coordinates directly from global pixel positions,
//! optional origin, and optional phase offset. Zero-heap and `#![no_std]` friendly:
//! filling a rectangle or clipped strip never allocates a full-size temporary image.

use crate::IRect;
use crate::pixel::Color;
use crate::surface::Canvas;

/// Boundary sampling mode for a [`TileBrush`] axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum TileMode {
    /// Wrap coordinates modulo `size` (periodic tiling).
    #[default]
    Repeat,
    /// Reflect back and forth at tile edges with period `2 * size` (no skipped column).
    ///
    /// For `size == 4`, sequential coordinates map to `0, 1, 2, 3, 3, 2, 1, 0, 0, 1, ...`.
    Mirror,
    /// Clamp coordinates to the valid range `0..size`.
    Clamp,
}

impl TileMode {
    /// Maps an integer coordinate `coord` into `0..size` according to `self`.
    ///
    /// Returns `None` if `size == 0`.
    #[inline]
    pub const fn sample_coord(self, coord: i32, size: usize) -> Option<usize> {
        if size == 0 {
            return None;
        }
        let s = size as i64;
        let c = coord as i64;
        let idx = match self {
            TileMode::Repeat => c.rem_euclid(s),
            TileMode::Mirror => {
                let period = s.saturating_mul(2);
                let m = c.rem_euclid(period);
                if m < s { m } else { period - 1 - m }
            }
            TileMode::Clamp => {
                if c < 0 {
                    0
                } else if c >= s {
                    s - 1
                } else {
                    c
                }
            }
        };
        Some(idx as usize)
    }
}

/// Small row-major pattern texture sampled with per-axis [`TileMode`], origin, and phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileBrush<'a> {
    pub width: usize,
    pub height: usize,
    pub pixels: &'a [Color],
    pub mode_x: TileMode,
    pub mode_y: TileMode,
    pub origin_x: i32,
    pub origin_y: i32,
    pub phase_x: i32,
    pub phase_y: i32,
}

impl<'a> TileBrush<'a> {
    /// Creates a new [`TileBrush`] with independent horizontal and vertical [`TileMode`]s.
    #[inline]
    pub const fn new(
        width: usize,
        height: usize,
        pixels: &'a [Color],
        mode_x: TileMode,
        mode_y: TileMode,
    ) -> Self {
        Self {
            width,
            height,
            pixels,
            mode_x,
            mode_y,
            origin_x: 0,
            origin_y: 0,
            phase_x: 0,
            phase_y: 0,
        }
    }

    /// Creates a new [`TileBrush`] using the same [`TileMode`] on both axes.
    #[inline]
    pub const fn uniform(width: usize, height: usize, pixels: &'a [Color], mode: TileMode) -> Self {
        Self::new(width, height, pixels, mode, mode)
    }

    /// Sets the global origin `(x, y)` from which column/row offsets are measured.
    #[inline]
    pub const fn with_origin(mut self, x: i32, y: i32) -> Self {
        self.origin_x = x;
        self.origin_y = y;
        self
    }

    /// Sets the integer phase shift `(dx, dy)` applied when sampling the pattern.
    #[inline]
    pub const fn with_phase(mut self, dx: i32, dy: i32) -> Self {
        self.phase_x = dx;
        self.phase_y = dy;
        self
    }

    /// Returns `true` if dimensions are non-zero and `pixels` holds at least `width * height` entries.
    #[inline]
    pub fn is_valid(&self) -> bool {
        let Some(len) = self.width.checked_mul(self.height) else {
            return false;
        };
        self.width > 0 && self.height > 0 && self.pixels.len() >= len
    }

    /// Samples the pattern at global pixel coordinate `(global_x, global_y)`.
    #[inline]
    pub fn sample(&self, global_x: i32, global_y: i32) -> Option<Color> {
        if !self.is_valid() {
            return None;
        }
        let local_x = global_x
            .wrapping_sub(self.origin_x)
            .wrapping_add(self.phase_x);
        let local_y = global_y
            .wrapping_sub(self.origin_y)
            .wrapping_add(self.phase_y);
        let sx = self.mode_x.sample_coord(local_x, self.width)?;
        let sy = self.mode_y.sample_coord(local_y, self.height)?;
        self.pixels.get(sy * self.width + sx).copied()
    }

    /// Fills `rect` (clipped to `canvas.clip_rect()`) using global coordinates.
    pub fn fill_rect<C: Canvas + ?Sized>(&self, canvas: &mut C, rect: IRect) {
        if !self.is_valid() {
            return;
        }
        let target = rect.intersect(canvas.clip_rect());
        if target.is_empty() {
            return;
        }
        for py in target.y0..target.y1 {
            let local_y = py.wrapping_sub(self.origin_y).wrapping_add(self.phase_y);
            let Some(sy) = self.mode_y.sample_coord(local_y, self.height) else {
                continue;
            };
            let row_base = sy * self.width;
            for px in target.x0..target.x1 {
                let local_x = px.wrapping_sub(self.origin_x).wrapping_add(self.phase_x);
                if let Some(sx) = self.mode_x.sample_coord(local_x, self.width)
                    && let Some(&color) = self.pixels.get(row_base + sx)
                {
                    canvas.set_pixel(px, py, color);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pixel::{Pixel, Xrgb8888};
    use crate::surface::StripBuffer;

    fn sample_pattern() -> [Color; 6] {
        [
            Color::rgb(10, 0, 0),
            Color::rgb(20, 0, 0),
            Color::rgb(30, 0, 0),
            Color::rgb(10, 100, 0),
            Color::rgb(20, 100, 0),
            Color::rgb(30, 100, 0),
        ]
    }

    fn read_pixel(pixels: &[Xrgb8888], clip: IRect, x: i32, y: i32) -> Color {
        let w = clip.width() as usize;
        let idx = (y - clip.y0) as usize * w + (x - clip.x0) as usize;
        pixels[idx].to_color()
    }

    #[test]
    fn sample_coord_modes_and_zero_size() {
        assert_eq!(TileMode::Repeat.sample_coord(0, 0), None);
        assert_eq!(TileMode::Mirror.sample_coord(0, 0), None);
        assert_eq!(TileMode::Clamp.sample_coord(0, 0), None);

        let repeat: [usize; 9] = core::array::from_fn(|i| {
            TileMode::Repeat
                .sample_coord(i as i32 - 3, 3)
                .unwrap()
        });
        assert_eq!(repeat, [0, 1, 2, 0, 1, 2, 0, 1, 2]);

        // Mirror must not skip edge columns (0,1,2,3,3,2,1,0,0,1,...)
        let mirror: [usize; 12] = core::array::from_fn(|i| {
            TileMode::Mirror
                .sample_coord(i as i32 - 2, 4)
                .unwrap()
        });
        assert_eq!(mirror, [1, 0, 0, 1, 2, 3, 3, 2, 1, 0, 0, 1]);

        let clamp: [usize; 7] = core::array::from_fn(|i| {
            TileMode::Clamp
                .sample_coord(i as i32 - 2, 3)
                .unwrap()
        });
        assert_eq!(clamp, [0, 0, 0, 1, 2, 2, 2]);
    }

    #[test]
    fn non_multiple_width_negative_origin_and_strip_clipping_match_reference() {
        let pat = sample_pattern();
        for mode in [TileMode::Repeat, TileMode::Mirror, TileMode::Clamp] {
            let brush = TileBrush::uniform(3, 2, &pat, mode)
                .with_origin(-2, -1)
                .with_phase(1, 3);

            let full_clip = IRect::new(0, 0, 11, 5);
            let top_clip = IRect::new(0, 0, 11, 2);
            let bot_clip = IRect::new(0, 2, 11, 3);

            // Reference single full canvas: 11x5 (non-multiple of 3x2)
            let mut full_pixels = [Xrgb8888::from_color(Color::BLACK); 11 * 5];
            {
                let mut full = StripBuffer::new(full_clip, &mut full_pixels).unwrap();
                brush.fill_rect(&mut full, full_clip);
            }

            // Render in two strips covering y=0..2 and y=2..5
            let mut top_pixels = [Xrgb8888::from_color(Color::BLACK); 11 * 2];
            {
                let mut top = StripBuffer::new(top_clip, &mut top_pixels).unwrap();
                brush.fill_rect(&mut top, full_clip);
            }

            let mut bot_pixels = [Xrgb8888::from_color(Color::BLACK); 11 * 3];
            {
                let mut bot = StripBuffer::new(bot_clip, &mut bot_pixels).unwrap();
                brush.fill_rect(&mut bot, full_clip);
            }

            for y in 0..5 {
                for x in 0..11 {
                    let expected = read_pixel(&full_pixels, full_clip, x, y);
                    assert_eq!(expected, brush.sample(x, y).unwrap());
                    let actual = if y < 2 {
                        read_pixel(&top_pixels, top_clip, x, y)
                    } else {
                        read_pixel(&bot_pixels, bot_clip, x, y)
                    };
                    assert_eq!(actual, expected, "mismatch at ({x}, {y}) for {mode:?}");
                }
            }
        }
    }

    #[test]
    fn phase_shift_samples_in_place() {
        let pat = sample_pattern();
        let b0 = TileBrush::uniform(3, 2, &pat, TileMode::Repeat);
        let b1 = b0.with_phase(2, 1);
        for y in -3..4 {
            for x in -4..5 {
                assert_eq!(b1.sample(x, y), b0.sample(x + 2, y + 1));
            }
        }
    }
}
