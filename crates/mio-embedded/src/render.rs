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

/// Pull-based output provider that lends a single row-span buffer for direct rendering,
/// inspired by Slint's `LineBufferProvider::process_line`.
///
/// The provider owns the working buffer (for example a DMA line buffer, ping-pong buffer,
/// or framebuffer row slice) and chooses its source and lifetime for each `(line, x_range)`
/// span. The [`FnOnce`] bound enforces at compile time that `render_fn` can be invoked at
/// most once per borrow.
pub trait LineBufferProvider<P: Pixel> {
    type Error;

    /// Lends a mutable slice covering columns `x_range` on physical row `line`, invokes
    /// `render_fn` once to fill it directly, and commits/flushes the rendered span.
    ///
    /// Implementations should return `Ok(())` without invoking `render_fn` if `x_range` is empty.
    fn process_line(
        &mut self,
        line: i32,
        x_range: core::ops::Range<i32>,
        render_fn: impl FnOnce(&mut [P]),
    ) -> Result<(), Self::Error>;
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

/// Renders all rectangles in `damage` using a caller-owned pixel strip buffer `strip_buf`,
/// flushing each strip to `sink`.
///
/// The strip height is chosen automatically from `strip_buf.len()` so narrow dirty regions
/// (such as a 1-pixel progress bar delta) flush in a single transfer when they fit.
pub fn render_strips<const N: usize, P, S, F>(
    damage: &DamageList<N>,
    clear_color: Color,
    strip_buf: &mut [P],
    sink: &mut S,
    mut draw: F,
) -> Result<FrameStats, S::Error>
where
    P: Pixel,
    S: DisplaySink<P>,
    F: FnMut(&mut StripBuffer<'_, P>),
{
    let mut stats = FrameStats::default();
    let pixel_bytes = core::mem::size_of::<P>() as u32;

    for &dirty in damage.as_slice() {
        for strip in StripIter::by_pixel_budget(dirty, strip_buf.len()) {
            let Some(mut canvas) = StripBuffer::new(strip, strip_buf) else {
                continue;
            };
            canvas.clear(clear_color);
            draw(&mut canvas);
            let pixels = canvas.pixels();
            sink.flush(strip, pixels)?;
            stats.flushes += 1;
            stats.pixels += pixels.len() as u32;
            stats.bytes += (pixels.len() as u32) * pixel_bytes;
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

/// Renders all rectangles in `damage` row by row by borrowing each row-span buffer directly
/// from `provider` via [`LineBufferProvider::process_line`].
///
/// Unlike [`render_strips`], this pull-based path requires no intermediate caller-owned strip
/// buffer: the output driver supplies the destination slice and commits it after `render_fn`
/// finishes. Empty damage rectangles never invoke `provider`.
pub fn render_lines<const N: usize, P, L, F>(
    damage: &DamageList<N>,
    clear_color: Color,
    provider: &mut L,
    mut draw: F,
) -> Result<FrameStats, L::Error>
where
    P: Pixel,
    L: LineBufferProvider<P>,
    F: FnMut(&mut StripBuffer<'_, P>),
{
    let mut stats = FrameStats::default();
    let pixel_bytes = core::mem::size_of::<P>() as u32;

    for &dirty in damage.as_slice() {
        if dirty.is_empty() {
            continue;
        }
        for line in dirty.y0..dirty.y1 {
            let row_rect = IRect {
                x0: dirty.x0,
                y0: line,
                x1: dirty.x1,
                y1: line + 1,
            };
            let mut rendered_pixels = 0u32;
            provider.process_line(line, dirty.x0..dirty.x1, |line_buf| {
                let Some(mut canvas) = StripBuffer::new(row_rect, line_buf) else {
                    return;
                };
                canvas.clear(clear_color);
                draw(&mut canvas);
                rendered_pixels = canvas.pixels().len() as u32;
            })?;
            stats.flushes += 1;
            stats.pixels += rendered_pixels;
            stats.bytes += rendered_pixels * pixel_bytes;
        }
    }

    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pixel::Rgb565;

    struct AlternatingLineProvider {
        bufs: [[Rgb565; 16]; 2],
        next_buf: usize,
        fb: [Rgb565; 16 * 8],
        fb_width: usize,
        commits: [(i32, i32, i32, usize); 16],
        commit_count: usize,
    }

    impl AlternatingLineProvider {
        fn new() -> Self {
            Self {
                bufs: [[Rgb565(0); 16]; 2],
                next_buf: 0,
                fb: [Rgb565(0); 16 * 8],
                fb_width: 16,
                commits: [(0, 0, 0, 0); 16],
                commit_count: 0,
            }
        }
    }

    impl LineBufferProvider<Rgb565> for AlternatingLineProvider {
        type Error = ();

        fn process_line(
            &mut self,
            line: i32,
            x_range: core::ops::Range<i32>,
            render_fn: impl FnOnce(&mut [Rgb565]),
        ) -> Result<(), Self::Error> {
            if x_range.is_empty() {
                return Ok(());
            }
            let len = (x_range.end - x_range.start) as usize;
            let buf_idx = self.next_buf;
            self.next_buf = 1 - self.next_buf;
            let slice = &mut self.bufs[buf_idx][..len];
            render_fn(slice);

            for (i, &px) in slice.iter().enumerate() {
                let x = x_range.start as usize + i;
                self.fb[line as usize * self.fb_width + x] = px;
            }
            self.commits[self.commit_count] = (line, x_range.start, x_range.end, buf_idx);
            self.commit_count += 1;
            Ok(())
        }
    }

    struct PushSink {
        flushes: usize,
        copies: usize,
        pixels: usize,
    }

    impl DisplaySink<Rgb565> for PushSink {
        type Error = ();

        fn flush(&mut self, _rect: IRect, pixels: &[Rgb565]) -> Result<(), Self::Error> {
            self.flushes += 1;
            self.copies += pixels.len();
            self.pixels += pixels.len();
            Ok(())
        }
    }

    #[test]
    fn render_lines_nonzero_offset_short_tail_and_alternating_buffers() {
        let mut damage = DamageList::<4>::new();
        // Non-zero column offset (x0 = 3), short tail (width = 5 < 16), 3 rows.
        damage.push(IRect::new(3, 2, 5, 3));

        let mut provider = AlternatingLineProvider::new();
        let bg = Color::rgb(16, 32, 48);
        let fg = Color::rgb(255, 0, 0);

        let stats = render_lines(&damage, bg, &mut provider, |canvas| {
            let r = canvas.clip_rect();
            canvas.set_pixel(r.x0, r.y0, fg);
        })
        .unwrap();

        assert_eq!(stats.flushes, 3);
        assert_eq!(stats.pixels, 15);
        assert_eq!(stats.bytes, 30);
        assert_eq!(provider.commit_count, 3);

        // Verify commit order and alternating buffer indices (0, 1, 0).
        assert_eq!(provider.commits[0], (2, 3, 8, 0));
        assert_eq!(provider.commits[1], (3, 3, 8, 1));
        assert_eq!(provider.commits[2], (4, 3, 8, 0));

        // Verify exact framebuffer coverage.
        let bg_px = Rgb565::from_color(bg);
        let fg_px = Rgb565::from_color(fg);
        for y in 0..8 {
            for x in 0..16 {
                let got = provider.fb[y * 16 + x];
                if (2..5).contains(&y) && (3..8).contains(&x) {
                    let expected = if x == 3 { fg_px } else { bg_px };
                    assert_eq!(got, expected, "mismatch at ({x}, {y})");
                } else {
                    assert_eq!(got, Rgb565(0), "unexpected write at ({x}, {y})");
                }
            }
        }
    }

    #[test]
    fn render_lines_empty_damage_never_calls_provider() {
        let damage = DamageList::<4>::new();
        let mut provider = AlternatingLineProvider::new();

        let stats = render_lines(&damage, Color::BLACK, &mut provider, |_| {
            panic!("draw must not be called for empty damage");
        })
        .unwrap();

        assert_eq!(stats, FrameStats::default());
        assert_eq!(provider.commit_count, 0);
    }

    #[test]
    fn render_lines_vs_render_strips_comparison() {
        let mut damage = DamageList::<4>::new();
        damage.push(IRect::new(2, 1, 6, 4)); // 24 pixels total

        // Push path: caller owns a strip buffer (minimum 1 row = 6 pixels for full width).
        let mut strip_buf = [Rgb565(0); 6];
        let mut sink = PushSink {
            flushes: 0,
            copies: 0,
            pixels: 0,
        };
        let push_stats = render_strips(&damage, Color::BLACK, &mut strip_buf, &mut sink, |_| {})
            .unwrap();

        // Pull path: zero caller-owned strip buffer; provider lends its own slice.
        let mut provider = AlternatingLineProvider::new();
        let pull_stats = render_lines(&damage, Color::BLACK, &mut provider, |_| {}).unwrap();

        assert_eq!(push_stats.pixels, pull_stats.pixels);
        assert_eq!(push_stats.bytes, pull_stats.bytes);
        assert_eq!(push_stats.flushes, 4);
        assert_eq!(pull_stats.flushes, 4);
        assert_eq!(sink.copies, 24);
        assert_eq!(provider.commit_count, 4);
    }
}
