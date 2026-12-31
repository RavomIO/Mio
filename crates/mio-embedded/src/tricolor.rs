//! Mutually exclusive black/accent dual-bitplane encoder for tricolor e-paper displays.
//!
//! This module maps rendered pixels to paper white, black, or a configurable accent ink and
//! packs each strip into two row-major, MSB-first 1-bpp planes (`black` and `accent`).
//! Every pixel is guaranteed to have at most one plane bit set:
//! - `White`:  `(black = 0, accent = 0)`
//! - `Black`:  `(black = 1, accent = 0)`
//! - `Accent`: `(black = 0, accent = 1)`
//!
//! Device refresh waveforms and panel command framing are intentionally out of scope.

use crate::IRect;
use crate::damage::{DamageList, StripIter};
use crate::pixel::{Color, Pixel};
use crate::render::FrameStats;
use crate::surface::{Canvas, StripBuffer};

/// Output ink classification for a tricolor e-paper pixel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum TricolorInk {
    /// Paper background (`black = 0, accent = 0`).
    #[default]
    White,
    /// Dark ink (`black = 1, accent = 0`).
    Black,
    /// Accent ink such as red or yellow (`black = 0, accent = 1`).
    Accent,
}

/// Configurable mapping from sRGB colors to paper white, black, and accent ink.
///
/// Transparent colors are first alpha-composited over [`Self::paper`].
/// Light anti-aliased edges with luma `>= light_edge_min_luma` map to [`TricolorInk::White`]
/// unless they are very close to [`Self::accent`] (within `accent_max_dist_sq / 4`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct TricolorPalette {
    /// Paper white background color used for alpha compositing.
    pub paper: Color,
    /// Target dark ink color.
    pub black: Color,
    /// Target accent ink color (e.g. red or yellow).
    pub accent: Color,
    /// Pixels with luma strictly below this threshold classify as [`TricolorInk::Black`]
    /// when not matched as accent.
    pub black_luma_threshold: u8,
    /// Maximum squared RGB Euclidean distance (`dr^2 + dg^2 + db^2`) to match [`Self::accent`].
    pub accent_max_dist_sq: u32,
    /// Light-edge luma floor: pixels at or above this luma stay [`TricolorInk::White`]
    /// unless closely matching [`Self::accent`].
    pub light_edge_min_luma: u8,
}

impl Default for TricolorPalette {
    fn default() -> Self {
        Self::DEFAULT_RED
    }
}

impl TricolorPalette {
    /// Default white / black / red tricolor palette.
    pub const DEFAULT_RED: Self = Self {
        paper: Color::WHITE,
        black: Color::BLACK,
        accent: Color::rgb(200, 32, 32),
        black_luma_threshold: 128,
        accent_max_dist_sq: 14_000,
        light_edge_min_luma: 200,
    };

    /// Creates a custom tricolor palette using default classification thresholds.
    #[inline]
    pub const fn new(paper: Color, black: Color, accent: Color) -> Self {
        Self {
            paper,
            black,
            accent,
            black_luma_threshold: 128,
            accent_max_dist_sq: 14_000,
            light_edge_min_luma: 200,
        }
    }

    /// Classifies `color` into a single mutually exclusive [`TricolorInk`].
    #[inline]
    pub const fn classify(&self, color: Color) -> TricolorInk {
        let c = Color::blend_over(self.paper, color, color.a);
        let luma = c.luma();
        let accent_d2 = rgb_dist_sq(c, self.accent);

        // Explicit light-edge rule: keep bright anti-aliased fringes on paper white
        // unless they are strongly tinted toward the accent color.
        if luma >= self.light_edge_min_luma && accent_d2 > self.accent_max_dist_sq / 4 {
            return TricolorInk::White;
        }

        let black_d2 = rgb_dist_sq(c, self.black);
        let paper_d2 = rgb_dist_sq(c, self.paper);
        if accent_d2 <= self.accent_max_dist_sq && accent_d2 < black_d2 && accent_d2 < paper_d2 {
            return TricolorInk::Accent;
        }

        if luma < self.black_luma_threshold {
            TricolorInk::Black
        } else {
            TricolorInk::White
        }
    }
}

#[inline]
const fn rgb_dist_sq(a: Color, b: Color) -> u32 {
    let dr = a.r as i32 - b.r as i32;
    let dg = a.g as i32 - b.g as i32;
    let db = a.b as i32 - b.b as i32;
    (dr * dr + dg * dg + db * db) as u32
}

/// Returns the row-packed byte stride for a 1-bpp plane of `width` pixels.
#[inline]
pub const fn row_stride_bytes(width: usize) -> usize {
    width.div_ceil(8)
}

/// Returns `true` if no bit is simultaneously set in both `black` and `accent` planes.
#[inline]
pub fn planes_are_mutually_exclusive(black: &[u8], accent: &[u8]) -> bool {
    let len = black.len().min(accent.len());
    let mut i = 0;
    while i < len {
        if (black[i] & accent[i]) != 0 {
            return false;
        }
        i += 1;
    }
    true
}

/// Writes a single pixel ink into MSB-first row-packed dual planes, guaranteeing mutual exclusion.
#[inline]
fn set_plane_bit(
    row: usize,
    col: usize,
    stride: usize,
    ink: TricolorInk,
    black_plane: &mut [u8],
    accent_plane: &mut [u8],
) {
    let idx = row * stride + (col >> 3);
    let mask = 0x80u8 >> (col & 7);
    // Always clear both planes first so no stale bit can leave both set.
    black_plane[idx] &= !mask;
    accent_plane[idx] &= !mask;
    match ink {
        TricolorInk::White => {}
        TricolorInk::Black => black_plane[idx] |= mask,
        TricolorInk::Accent => accent_plane[idx] |= mask,
    }
}

/// Encodes a row-major strip of `Color` pixels into mutually exclusive `black_plane` and
/// `accent_plane` buffers.
///
/// Returns `Some(bytes_per_plane)` on success, or `None` if `pixels` or either plane buffer is
/// smaller than required.
pub fn encode_tricolor_colors(
    width: usize,
    height: usize,
    pixels: &[Color],
    palette: &TricolorPalette,
    black_plane: &mut [u8],
    accent_plane: &mut [u8],
) -> Option<usize> {
    let expected_pixels = width.checked_mul(height)?;
    let stride = row_stride_bytes(width);
    let plane_bytes = stride.checked_mul(height)?;
    if pixels.len() < expected_pixels
        || black_plane.len() < plane_bytes
        || accent_plane.len() < plane_bytes
    {
        return None;
    }

    black_plane[..plane_bytes].fill(0);
    accent_plane[..plane_bytes].fill(0);

    for row in 0..height {
        let row_offset = row * width;
        for col in 0..width {
            let ink = palette.classify(pixels[row_offset + col]);
            set_plane_bit(row, col, stride, ink, black_plane, accent_plane);
        }
    }

    Some(plane_bytes)
}

/// Encodes a row-major strip of [`Pixel`] values into mutually exclusive `black_plane` and
/// `accent_plane` buffers.
///
/// Returns `Some(bytes_per_plane)` on success, or `None` if `pixels` or either plane buffer is
/// smaller than required.
pub fn encode_tricolor_strip<P: Pixel>(
    width: usize,
    height: usize,
    pixels: &[P],
    palette: &TricolorPalette,
    black_plane: &mut [u8],
    accent_plane: &mut [u8],
) -> Option<usize> {
    let expected_pixels = width.checked_mul(height)?;
    let stride = row_stride_bytes(width);
    let plane_bytes = stride.checked_mul(height)?;
    if pixels.len() < expected_pixels
        || black_plane.len() < plane_bytes
        || accent_plane.len() < plane_bytes
    {
        return None;
    }

    black_plane[..plane_bytes].fill(0);
    accent_plane[..plane_bytes].fill(0);

    for row in 0..height {
        let row_offset = row * width;
        for col in 0..width {
            let ink = palette.classify(pixels[row_offset + col].to_color());
            set_plane_bit(row, col, stride, ink, black_plane, accent_plane);
        }
    }

    Some(plane_bytes)
}

/// Output sink receiving mutually exclusive tricolor EPD bitplane strips.
pub trait TricolorSink {
    type Error;

    /// Flushes a strip at `rect` with `row_stride` bytes per row in both `black` and `accent`.
    fn flush_tricolor(
        &mut self,
        rect: IRect,
        row_stride: usize,
        black: &[u8],
        accent: &[u8],
    ) -> Result<(), Self::Error>;
}

/// Renders all rectangles in `damage` into a caller-owned `strip_buf`, encodes each strip into
/// mutually exclusive `black_buf` / `accent_buf` planes, and flushes them to `sink`.
#[allow(clippy::too_many_arguments)]
pub fn render_tricolor_strips<const N: usize, P, S, F>(
    damage: &DamageList<N>,
    palette: &TricolorPalette,
    strip_buf: &mut [P],
    black_buf: &mut [u8],
    accent_buf: &mut [u8],
    sink: &mut S,
    mut draw: F,
) -> Result<FrameStats, S::Error>
where
    P: Pixel,
    S: TricolorSink,
    F: FnMut(&mut StripBuffer<'_, P>),
{
    let mut stats = FrameStats::default();

    for &dirty in damage.as_slice() {
        let stride = row_stride_bytes(dirty.width().max(0) as usize);
        if stride == 0 {
            continue;
        }
        let max_rows_by_plane = black_buf.len().min(accent_buf.len()) / stride;
        let max_pixels_by_plane = max_rows_by_plane.saturating_mul(dirty.width().max(0) as usize);
        let budget = strip_buf.len().min(max_pixels_by_plane);
        if budget == 0 {
            continue;
        }

        for strip in StripIter::by_pixel_budget(dirty, budget) {
            let Some(mut canvas) = StripBuffer::new(strip, strip_buf) else {
                continue;
            };
            canvas.clear(palette.paper);
            draw(&mut canvas);
            let pixels = canvas.pixels();
            let w = strip.width().max(0) as usize;
            let h = strip.height().max(0) as usize;
            let Some(plane_bytes) =
                encode_tricolor_strip(w, h, pixels, palette, black_buf, accent_buf)
            else {
                continue;
            };
            sink.flush_tricolor(
                strip,
                stride,
                &black_buf[..plane_bytes],
                &accent_buf[..plane_bytes],
            )?;
            stats.flushes += 1;
            stats.pixels += pixels.len() as u32;
            stats.bytes += (plane_bytes * 2) as u32;
        }
    }

    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pixel::Xrgb8888;

    #[test]
    fn swatches_map_mutually_exclusively() {
        let palette = TricolorPalette::DEFAULT_RED;
        let colors = [
            Color::WHITE,
            Color::BLACK,
            palette.accent,
            Color::rgb(250, 250, 250),
            Color::rgb(40, 40, 40),
            Color::rgb(220, 40, 40),
            Color::rgb(245, 210, 210), // light red AA edge -> white
            Color::rgba(200, 32, 32, 64), // translucent red over white
            Color::rgba(0, 0, 0, 96),     // translucent black over white
            Color::TRANSPARENT,
        ];
        let mut black = [0u8; 2];
        let mut accent = [0u8; 2];
        let bytes = encode_tricolor_colors(colors.len(), 1, &colors, &palette, &mut black, &mut accent)
            .expect("buffer fits");
        assert_eq!(bytes, 2);
        assert!(planes_are_mutually_exclusive(&black[..bytes], &accent[..bytes]));

        assert_eq!(palette.classify(Color::WHITE), TricolorInk::White);
        assert_eq!(palette.classify(Color::BLACK), TricolorInk::Black);
        assert_eq!(palette.classify(palette.accent), TricolorInk::Accent);
        assert_eq!(palette.classify(Color::rgb(245, 210, 210)), TricolorInk::White);
        assert_eq!(palette.classify(Color::TRANSPARENT), TricolorInk::White);
    }

    #[test]
    fn render_tricolor_strips_splits_and_stays_disjoint() {
        struct CaptureSink {
            flushes: usize,
            all_exclusive: bool,
        }
        impl TricolorSink for CaptureSink {
            type Error = ();
            fn flush_tricolor(
                &mut self,
                _rect: IRect,
                _row_stride: usize,
                black: &[u8],
                accent: &[u8],
            ) -> Result<(), Self::Error> {
                self.flushes += 1;
                if !planes_are_mutually_exclusive(black, accent) {
                    self.all_exclusive = false;
                }
                Ok(())
            }
        }

        let palette = TricolorPalette::DEFAULT_RED;
        let mut damage = DamageList::<4>::new();
        damage.push(IRect::new(0, 0, 16, 8));

        let mut strip_buf = [Xrgb8888::WHITE; 32]; // 2 rows per strip
        let mut black_buf = [0u8; 16];
        let mut accent_buf = [0u8; 16];
        let mut sink = CaptureSink {
            flushes: 0,
            all_exclusive: true,
        };

        let stats = render_tricolor_strips(
            &damage,
            &palette,
            &mut strip_buf,
            &mut black_buf,
            &mut accent_buf,
            &mut sink,
            |canvas| {
                canvas.fill_rect(IRect::new(0, 0, 6, 8), Color::BLACK);
                canvas.fill_rect(IRect::new(6, 0, 6, 8), palette.accent);
                canvas.fill_rect(IRect::new(4, 2, 8, 4), Color::rgba(200, 32, 32, 128));
            },
        )
        .expect("render ok");

        assert_eq!(sink.flushes, 4);
        assert!(sink.all_exclusive);
        assert_eq!(stats.flushes, 4);
        assert_eq!(stats.pixels, 16 * 8);
    }

    #[test]
    fn insufficient_buffers_return_none() {
        let palette = TricolorPalette::DEFAULT_RED;
        let pixels = [Color::BLACK; 8];
        let mut black = [0u8; 1];
        let mut accent = [0u8; 1];
        assert_eq!(
            encode_tricolor_colors(8, 2, &pixels, &palette, &mut black, &mut accent),
            None
        );
    }
}
