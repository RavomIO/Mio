//! Display sink traits and damage-driven strip/page render loops.
//!
//! When `damage` is empty (idle frame), zero pixels are rendered and zero bytes are flushed.

use crate::IRect;
use crate::damage::{DamageList, PageIter, StripIter};
use crate::pixel::{Color, Pixel};
use crate::surface::{Canvas, MonoPageBuffer, StripBuffer};

/// Output sink receiving row-major rendered pixel strips (ST7789 SPI, Linux `/dev/fb0`, desktop).
pub trait DisplaySink<P: Pixel> {
    type Error;

    /// Flushes `pixels` (`rect.width() * rect.height()` elements) to physical region `rect`.
    fn flush(&mut self, rect: IRect, pixels: &[P]) -> Result<(), Self::Error>;
}

/// Output sink receiving u8g2 / SSD1306 vertical-byte 8-pixel monochrome pages.
pub trait MonoPageSink {
    type Error;

    /// Flushes `bytes` (`rect.width()` bytes) to page `page` starting at column `x0`.
    fn flush_page(&mut self, page: u8, x0: i32, bytes: &[u8]) -> Result<(), Self::Error>;
}

/// Summary statistics returned by a render pass (useful for benchmarking SPI/bus traffic).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct FrameStats {
    /// Number of strip/page flush calls issued to the sink.
    pub flushes: u32,
    /// Total logical pixels flushed (for `MonoPage`, counts `bytes.len() * 8` or actual page pixels).
    pub pixels: u32,
    /// Total payload bytes flushed to the sink.
    pub bytes: u32,
}

/// Error returned by [`render_strips_checked`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum RenderError<E> {
    /// `damage` was non-empty, but the provided pixel buffer had zero capacity.
    EmptyBuffer,
    /// The underlying display sink returned an error during `flush`.
    Sink(E),
}

fn flush_strip<P, S, F>(
    rect: IRect,
    clear_color: Color,
    strip_buf: &mut [P],
    sink: &mut S,
    draw: &mut F,
    pixel_bytes: u32,
    stats: &mut FrameStats,
) -> Result<(), S::Error>
where
    P: Pixel,
    S: DisplaySink<P>,
    F: FnMut(&mut StripBuffer<'_, P>),
{
    let Some(mut canvas) = StripBuffer::new(rect, strip_buf) else {
        return Ok(());
    };
    canvas.clear(clear_color);
    draw(&mut canvas);
    let pixels = canvas.pixels();
    sink.flush(rect, pixels)?;
    stats.flushes += 1;
    stats.pixels += pixels.len() as u32;
    stats.bytes += (pixels.len() as u32) * pixel_bytes;
    Ok(())
}

/// Renders all rectangles in `damage` using a caller-owned pixel strip buffer `strip_buf`,
/// flushing each strip (or horizontal tile when a dirty rectangle is wider than `strip_buf`)
/// to `sink`.
///
/// The strip height is chosen automatically from `strip_buf.len()` so narrow dirty regions
/// (such as a 1-pixel progress bar delta) flush in a single transfer when they fit.
///
/// When `strip_buf` is empty, no flushes are issued and `Ok(FrameStats::default())` is
/// returned. Call [`render_strips_checked`] to distinguish zero-capacity buffers from an
/// empty damage list.
pub fn render_strips<const N: usize, P, S, F>(
    damage: &DamageList<N>,
    clear_color: Color,
    strip_buf: &mut [P],
    sink: &mut S,
    draw: F,
) -> Result<FrameStats, S::Error>
where
    P: Pixel,
    S: DisplaySink<P>,
    F: FnMut(&mut StripBuffer<'_, P>),
{
    match render_strips_checked(damage, clear_color, strip_buf, sink, draw) {
        Ok(stats) => Ok(stats),
        Err(RenderError::EmptyBuffer) => Ok(FrameStats::default()),
        Err(RenderError::Sink(err)) => Err(err),
    }
}

/// Checked variant of [`render_strips`] that returns [`RenderError::EmptyBuffer`] when
/// `damage` is non-empty and `strip_buf` has zero length.
///
/// When `damage` is empty, returns `Ok(FrameStats::default())` even if `strip_buf` is empty.
/// When a dirty rectangle is wider than `strip_buf.len()`, it is tiled horizontally row by
/// row so no damaged pixel is silently skipped.
pub fn render_strips_checked<const N: usize, P, S, F>(
    damage: &DamageList<N>,
    clear_color: Color,
    strip_buf: &mut [P],
    sink: &mut S,
    mut draw: F,
) -> Result<FrameStats, RenderError<S::Error>>
where
    P: Pixel,
    S: DisplaySink<P>,
    F: FnMut(&mut StripBuffer<'_, P>),
{
    let mut stats = FrameStats::default();
    if damage.is_empty() {
        return Ok(stats);
    }
    if strip_buf.is_empty() {
        return Err(RenderError::EmptyBuffer);
    }

    let pixel_bytes = core::mem::size_of::<P>() as u32;
    let max_cols = strip_buf.len().min(i32::MAX as usize) as i32;

    for &dirty in damage.as_slice() {
        if dirty.is_empty() {
            continue;
        }
        let w = dirty.width() as usize;
        if w <= strip_buf.len() {
            for strip in StripIter::by_pixel_budget(dirty, strip_buf.len()) {
                flush_strip(
                    strip,
                    clear_color,
                    strip_buf,
                    sink,
                    &mut draw,
                    pixel_bytes,
                    &mut stats,
                )
                .map_err(RenderError::Sink)?;
            }
        } else {
            let mut y = dirty.y0;
            while y < dirty.y1 {
                let mut x = dirty.x0;
                while x < dirty.x1 {
                    let x1 = x.saturating_add(max_cols).min(dirty.x1);
                    let tile = IRect {
                        x0: x,
                        y0: y,
                        x1,
                        y1: y.saturating_add(1),
                    };
                    flush_strip(
                        tile,
                        clear_color,
                        strip_buf,
                        sink,
                        &mut draw,
                        pixel_bytes,
                        &mut stats,
                    )
                    .map_err(RenderError::Sink)?;
                    x = x1;
                }
                y = y.saturating_add(1);
            }
        }
    }

    Ok(stats)
}


/// Renders all rectangles in `damage` into u8g2-style 8-row vertical-byte pages using a
/// caller-owned `page_buf` (e.g. `[u8; 128]` for a 128×64 OLED), flushing each page to `sink`.
pub fn render_mono_pages<const N: usize, S, F>(
    damage: &DamageList<N>,
    screen_height: i32,
    clear_color: Color,
    page_buf: &mut [u8],
    sink: &mut S,
    mut draw: F,
) -> Result<FrameStats, S::Error>
where
    S: MonoPageSink,
    F: FnMut(&mut MonoPageBuffer<'_>),
{
    let mut stats = FrameStats::default();

    for &dirty in damage.as_slice() {
        for mp in PageIter::new(dirty, screen_height) {
            // If a dirty rect is wider than `page_buf`, split horizontally into column chunks.
            let max_cols = page_buf.len().min(i32::MAX as usize) as i32;
            if max_cols == 0 {
                break;
            }
            let mut x = mp.rect.x0;
            while x < mp.rect.x1 {
                let x1 = x.saturating_add(max_cols).min(mp.rect.x1);
                let slice_rect = IRect {
                    x0: x,
                    y0: mp.rect.y0,
                    x1,
                    y1: mp.rect.y1,
                };
                if let Some(mut canvas) = MonoPageBuffer::new(mp.page, slice_rect, page_buf) {
                    canvas.clear(clear_color);
                    draw(&mut canvas);
                    let bytes = canvas.bytes();
                    sink.flush_page(mp.page, x, bytes)?;
                    stats.flushes += 1;
                    stats.bytes += bytes.len() as u32;
                    stats.pixels += (bytes.len() as u32) * (slice_rect.height() as u32);
                }
                x = x1;
            }
        }
    }

    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pixel::Rgb565;

    struct CoverageSink {
        flushes: std::vec::Vec<(IRect, usize)>,
        width: i32,
        hits: std::vec::Vec<u32>,
    }

    impl CoverageSink {
        fn new(width: i32, height: i32) -> Self {
            Self {
                flushes: std::vec::Vec::new(),
                width,
                hits: std::vec![0; (width * height) as usize],
            }
        }
    }

    impl DisplaySink<Rgb565> for CoverageSink {
        type Error = ();

        fn flush(&mut self, rect: IRect, pixels: &[Rgb565]) -> Result<(), Self::Error> {
            assert_eq!(pixels.len(), (rect.width() * rect.height()) as usize);
            self.flushes.push((rect, pixels.len()));
            for y in rect.y0..rect.y1 {
                for x in rect.x0..rect.x1 {
                    let idx = (y * self.width + x) as usize;
                    self.hits[idx] += 1;
                }
            }
            Ok(())
        }
    }

    #[test]
    fn strip_iter_by_pixel_budget_keeps_empty_contract_when_wider_than_budget() {
        let rect = IRect::new(0, 0, 284, 2);
        assert_eq!(StripIter::by_pixel_budget(rect, 128).count(), 0);
    }

    #[test]
    fn render_strips_tiles_284x2_with_128_pixel_buffer_without_overlap_or_gaps() {
        let mut damage = DamageList::<4>::new();
        damage.push(IRect::new(0, 0, 284, 2));
        let mut buf = [Rgb565::BLACK; 128];
        let mut sink = CoverageSink::new(284, 2);

        let stats = render_strips(&damage, Color::BLACK, &mut buf, &mut sink, |_c| {}).unwrap();

        assert_eq!(stats.flushes, 6);
        assert_eq!(stats.pixels, 568);
        assert_eq!(stats.bytes, 568 * 2);
        assert!(sink.hits.iter().all(|&count| count == 1));
    }

    #[test]
    fn render_strips_exact_width_and_width_minus_one() {
        // Exact width: 128x2 fits 1 row per strip.
        let mut exact = DamageList::<4>::new();
        exact.push(IRect::new(0, 0, 128, 2));
        let mut buf = [Rgb565::BLACK; 128];
        let mut sink = CoverageSink::new(128, 2);
        let stats = render_strips(&exact, Color::BLACK, &mut buf, &mut sink, |_c| {}).unwrap();
        assert_eq!(stats.flushes, 2);
        assert_eq!(stats.pixels, 256);
        assert!(sink.hits.iter().all(|&count| count == 1));

        // Buffer is width - 1: 129x2 with 128-pixel buffer must tile horizontally.
        let mut over = DamageList::<4>::new();
        over.push(IRect::new(0, 0, 129, 2));
        let mut sink2 = CoverageSink::new(129, 2);
        let stats2 = render_strips(&over, Color::BLACK, &mut buf, &mut sink2, |_c| {}).unwrap();
        assert_eq!(stats2.flushes, 4);
        assert_eq!(stats2.pixels, 258);
        assert!(sink2.hits.iter().all(|&count| count == 1));
    }

    #[test]
    fn render_strips_clips_negative_coordinates_via_damage_bounds() {
        let mut damage = DamageList::<4>::with_bounds(IRect::new(0, 0, 200, 10));
        damage.push(IRect::new(-10, -2, 160, 4));
        let mut buf = [Rgb565::BLACK; 128];
        let mut sink = CoverageSink::new(200, 10);

        let stats = render_strips(&damage, Color::BLACK, &mut buf, &mut sink, |_c| {}).unwrap();
        // Clipped to (0,0)..(150,2) = 150x2 = 300 pixels, tiled 128 + 22 per row.
        assert_eq!(stats.flushes, 4);
        assert_eq!(stats.pixels, 300);
        for y in 0..2 {
            for x in 0..150 {
                assert_eq!(sink.hits[(y * 200 + x) as usize], 1);
            }
            for x in 150..200 {
                assert_eq!(sink.hits[(y * 200 + x) as usize], 0);
            }
        }
    }

    #[test]
    fn render_strips_checked_distinguishes_empty_buffer_from_no_damage() {
        let mut empty_buf: [Rgb565; 0] = [];
        let mut sink = CoverageSink::new(16, 16);

        let no_damage = DamageList::<4>::new();
        assert_eq!(
            render_strips_checked(&no_damage, Color::BLACK, &mut empty_buf, &mut sink, |_c| {}),
            Ok(FrameStats::default())
        );

        let mut with_damage = DamageList::<4>::new();
        with_damage.push(IRect::new(0, 0, 4, 4));
        assert_eq!(
            render_strips_checked(
                &with_damage,
                Color::BLACK,
                &mut empty_buf,
                &mut sink,
                |_c| {}
            ),
            Err(RenderError::EmptyBuffer)
        );
        // Unchecked entry point stays safe and flushes nothing.
        assert_eq!(
            render_strips(&with_damage, Color::BLACK, &mut empty_buf, &mut sink, |_c| {}),
            Ok(FrameStats::default())
        );
    }

    #[test]
    fn render_strips_handles_mixed_narrow_and_wide_dirty_rects() {
        let mut damage = DamageList::<4>::new();
        damage.push(IRect::new(0, 0, 10, 4)); // fits in single strip (40 px)
        damage.push(IRect::new(0, 10, 150, 2)); // wider than 128 -> 4 tiles (300 px)
        let mut buf = [Rgb565::BLACK; 128];
        let mut sink = CoverageSink::new(150, 12);

        let stats = render_strips(&damage, Color::BLACK, &mut buf, &mut sink, |_c| {}).unwrap();
        assert_eq!(stats.flushes, 5);
        assert_eq!(stats.pixels, 340);
        for y in 0..4 {
            for x in 0..10 {
                assert_eq!(sink.hits[(y * 150 + x) as usize], 1);
            }
        }
        for y in 10..12 {
            for x in 0..150 {
                assert_eq!(sink.hits[(y * 150 + x) as usize], 1);
            }
        }
    }
}
