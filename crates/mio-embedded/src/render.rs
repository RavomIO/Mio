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

/// Maximum number of disjoint `(page, x0..x1)` spans buffered during `render_mono_pages`
/// coalescing (zero heap; fixed stack array).
const MAX_PAGE_SPANS: usize = 32;

/// A coalesced horizontal column span on a single 8-row OLED page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PageSpan {
    page: u8,
    x0: i32,
    x1: i32,
    y0: i32,
    y1: i32,
}

impl PageSpan {
    const EMPTY: Self = Self {
        page: 0,
        x0: 0,
        x1: 0,
        y0: 0,
        y1: 0,
    };

    #[inline]
    fn overlaps_or_touches(self, other: Self) -> bool {
        self.page == other.page && self.x0 <= other.x1 && other.x0 <= self.x1
    }
}

fn flush_page_span<S, F>(
    span: PageSpan,
    clear_color: Color,
    page_buf: &mut [u8],
    sink: &mut S,
    stats: &mut FrameStats,
    draw: &mut F,
) -> Result<(), S::Error>
where
    S: MonoPageSink,
    F: FnMut(&mut MonoPageBuffer<'_>),
{
    let max_cols = page_buf.len().min(i32::MAX as usize) as i32;
    if max_cols == 0 || span.x0 >= span.x1 || span.y0 >= span.y1 {
        return Ok(());
    }
    let mut x = span.x0;
    while x < span.x1 {
        let x1 = x.saturating_add(max_cols).min(span.x1);
        let slice_rect = IRect {
            x0: x,
            y0: span.y0,
            x1,
            y1: span.y1,
        };
        if let Some(mut canvas) = MonoPageBuffer::new(span.page, slice_rect, page_buf) {
            canvas.clear(clear_color);
            draw(&mut canvas);
            let bytes = canvas.bytes();
            sink.flush_page(span.page, x, bytes)?;
            stats.flushes += 1;
            stats.bytes += bytes.len() as u32;
            stats.pixels += (bytes.len() as u32) * (slice_rect.height() as u32);
        }
        x = x1;
    }
    Ok(())
}

/// Renders all rectangles in `damage` into u8g2-style 8-row vertical-byte pages using a
/// caller-owned `page_buf` (e.g. `[u8; 128]` for a 128×64 OLED), flushing each page to `sink`.
///
/// Separate dirty rectangles that project onto the same physical 8-row page with overlapping
/// or adjacent column ranges are coalesced into a single span before rendering so those columns
/// are drawn and flushed only once. Disjoint spans on the same page are kept separate. The last
/// page is clipped to `screen_height` for displays whose height is not a multiple of 8.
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
    if page_buf.is_empty() || screen_height <= 0 {
        return Ok(stats);
    }

    let mut spans = [PageSpan::EMPTY; MAX_PAGE_SPANS];
    let mut len = 0usize;

    for &dirty in damage.as_slice() {
        for mp in PageIter::new(dirty, screen_height) {
            if mp.rect.x0 >= mp.rect.x1 || mp.rect.y0 >= mp.rect.y1 {
                continue;
            }
            let mut candidate = PageSpan {
                page: mp.page,
                x0: mp.rect.x0,
                x1: mp.rect.x1,
                y0: mp.rect.y0,
                y1: mp.rect.y1,
            };

            // Iteratively absorb any buffered span on the same page that overlaps or touches.
            let mut i = 0;
            while i < len {
                if spans[i].overlaps_or_touches(candidate) {
                    candidate.x0 = candidate.x0.min(spans[i].x0);
                    candidate.x1 = candidate.x1.max(spans[i].x1);
                    candidate.y0 = candidate.y0.min(spans[i].y0);
                    candidate.y1 = candidate.y1.max(spans[i].y1);
                    len -= 1;
                    spans[i] = spans[len];
                    i = 0;
                } else {
                    i += 1;
                }
            }

            if len < MAX_PAGE_SPANS {
                spans[len] = candidate;
                len += 1;
            } else {
                // Capacity exhausted: first try merging into any span on the same page
                // so no damaged column is lost.
                let mut merged = false;
                for existing in &mut spans[..len] {
                    if existing.page == candidate.page {
                        existing.x0 = existing.x0.min(candidate.x0);
                        existing.x1 = existing.x1.max(candidate.x1);
                        existing.y0 = existing.y0.min(candidate.y0);
                        existing.y1 = existing.y1.max(candidate.y1);
                        merged = true;
                        break;
                    }
                }
                if !merged {
                    // Flush the candidate immediately to keep stack memory bounded.
                    flush_page_span(
                        candidate,
                        clear_color,
                        page_buf,
                        sink,
                        &mut stats,
                        &mut draw,
                    )?;
                }
            }
        }
    }

    // Flush buffered spans in deterministic (page, x0) order.
    let buffered = &mut spans[..len];
    for i in 1..buffered.len() {
        let key = buffered[i];
        let mut j = i;
        while j > 0 && (buffered[j - 1].page, buffered[j - 1].x0) > (key.page, key.x0) {
            buffered[j] = buffered[j - 1];
            j -= 1;
        }
        buffered[j] = key;
    }

    for &span in buffered.iter() {
        flush_page_span(span, clear_color, page_buf, sink, &mut stats, &mut draw)?;
    }

    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::damage::DamageList;

    struct RecordingMonoSink {
        width: usize,
        height: usize,
        fb: [u8; 128 * 64 / 8],
        calls: [(u8, i32, usize); 64],
        call_count: usize,
    }

    impl RecordingMonoSink {
        fn new(width: usize, height: usize) -> Self {
            Self {
                width,
                height,
                fb: [0u8; 128 * 64 / 8],
                calls: [(0, 0, 0); 64],
                call_count: 0,
            }
        }

        fn set_pixel(&mut self, x: usize, y: usize, on: bool) {
            if x >= self.width || y >= self.height {
                return;
            }
            let page = y / 8;
            let bit = y % 8;
            let idx = page * self.width + x;
            if on {
                self.fb[idx] |= 1 << bit;
            } else {
                self.fb[idx] &= !(1 << bit);
            }
        }
    }

    impl MonoPageSink for RecordingMonoSink {
        type Error = ();

        fn flush_page(&mut self, page: u8, x0: i32, bytes: &[u8]) -> Result<(), Self::Error> {
            if self.call_count < self.calls.len() {
                self.calls[self.call_count] = (page, x0, bytes.len());
                self.call_count += 1;
            }
            let p = page as usize;
            let base = p * self.width + x0 as usize;
            for (i, &b) in bytes.iter().enumerate() {
                let x = x0 as usize + i;
                if x < self.width && p * 8 < self.height {
                    let valid_bits = (self.height - p * 8).min(8);
                    let mask = if valid_bits >= 8 {
                        0xFF
                    } else {
                        (1u8 << valid_bits) - 1
                    };
                    self.fb[base + i] = b & mask;
                }
            }
            Ok(())
        }
    }

    fn draw_checker(canvas: &mut MonoPageBuffer<'_>) {
        let clip = canvas.clip_rect();
        for y in clip.y0..clip.y1 {
            for x in clip.x0..clip.x1 {
                if (x + y) % 2 == 0 {
                    canvas.set_pixel(x, y, Color::WHITE);
                }
            }
        }
    }

    #[test]
    fn coalesces_overlapping_and_adjacent_same_page_spans() {
        let mut dmg = DamageList::<8>::with_bounds(IRect::new(0, 0, 128, 64));
        // Two rects separated in Y so DamageList keeps them distinct, yet both hit page 0.
        dmg.push(IRect::new(10, 0, 30, 2)); // page 0: 10..40
        dmg.push(IRect::new(25, 5, 25, 2)); // page 0: 25..50 (overlaps 10..40)
        dmg.push(IRect::new(50, 1, 10, 1)); // page 0: 50..60 (adjacent to 10..50)
        assert_eq!(dmg.len(), 3);

        let mut buf = [0u8; 128];
        let mut sink = RecordingMonoSink::new(128, 64);
        let stats = render_mono_pages(&dmg, 64, Color::BLACK, &mut buf, &mut sink, draw_checker)
            .unwrap();

        assert_eq!(stats.flushes, 1);
        assert_eq!(stats.bytes, 50); // cols 10..60
        assert_eq!(stats.pixels, 50 * 8);
        assert_eq!(sink.calls[0], (0, 10, 50));

        // Verify against reference checkerboard on cols 10..60, page 0.
        let mut expected = RecordingMonoSink::new(128, 64);
        for y in 0..8 {
            for x in 10..60 {
                expected.set_pixel(x, y, (x + y) % 2 == 0);
            }
        }
        assert_eq!(sink.fb, expected.fb);
    }

    #[test]
    fn keeps_disjoint_same_page_spans_separate() {
        let mut dmg = DamageList::<8>::with_bounds(IRect::new(0, 0, 128, 64));
        dmg.push(IRect::new(0, 0, 16, 4)); // page 0: 0..16
        dmg.push(IRect::new(80, 0, 16, 4)); // page 0: 80..96

        let mut buf = [0u8; 128];
        let mut sink = RecordingMonoSink::new(128, 64);
        let stats = render_mono_pages(&dmg, 64, Color::BLACK, &mut buf, &mut sink, draw_checker)
            .unwrap();

        assert_eq!(stats.flushes, 2);
        assert_eq!(stats.bytes, 32);
        assert_eq!(sink.calls[0], (0, 0, 16));
        assert_eq!(sink.calls[1], (0, 80, 16));
    }

    #[test]
    fn clips_last_page_for_non_multiple_of_8_height() {
        let height = 50; // 7 pages: 0..6 (full 8 rows), page 6 has 2 rows (48..50)
        let mut dmg = DamageList::<4>::with_bounds(IRect::new(0, 0, 128, height));
        dmg.push(IRect::new(4, 46, 20, 4)); // spans page 5 (46..48) and page 6 (48..50)

        let mut buf = [0u8; 128];
        let mut sink = RecordingMonoSink::new(128, height as usize);
        let stats = render_mono_pages(&dmg, height, Color::BLACK, &mut buf, &mut sink, draw_checker)
            .unwrap();

        assert_eq!(stats.flushes, 2);
        assert_eq!(stats.bytes, 40); // 20 bytes on page 5 + 20 bytes on page 6
        assert_eq!(stats.pixels, 20 * 8 + 20 * 2); // page 6 clipped to 2 rows

        let mut expected = RecordingMonoSink::new(128, height as usize);
        for y in 40..50 {
            for x in 4..24 {
                expected.set_pixel(x, y, (x + y) % 2 == 0);
            }
        }
        assert_eq!(sink.fb, expected.fb);
    }

    #[test]
    fn ignores_zero_width_and_empty_damage() {
        let mut dmg = DamageList::<4>::with_bounds(IRect::new(0, 0, 128, 64));
        dmg.push(IRect::new(10, 10, 0, 8));
        dmg.push(IRect::new(10, 10, 8, 0));

        let mut buf = [0u8; 128];
        let mut sink = RecordingMonoSink::new(128, 64);
        let stats = render_mono_pages(&dmg, 64, Color::BLACK, &mut buf, &mut sink, draw_checker)
            .unwrap();

        assert_eq!(stats.flushes, 0);
        assert_eq!(stats.bytes, 0);
        assert_eq!(stats.pixels, 0);
    }

    #[test]
    fn handles_span_buffer_overflow_without_dropping_pixels() {
        // 36 disjoint 2px-wide spans on page 0 -> exceeds MAX_PAGE_SPANS (32).
        let mut dmg = DamageList::<64>::with_bounds(IRect::new(0, 0, 128, 64));
        for i in 0..36 {
            dmg.push(IRect::new(i * 3, 0, 2, 4));
        }
        assert_eq!(dmg.len(), 36);

        let mut buf = [0u8; 128];
        let mut sink = RecordingMonoSink::new(128, 64);
        let stats = render_mono_pages(&dmg, 64, Color::BLACK, &mut buf, &mut sink, draw_checker)
            .unwrap();

        assert!(stats.flushes <= 32);
        // Every damaged column in page 0 must match the reference checkerboard.
        for i in 0..36 {
            let x0 = (i * 3) as usize;
            for (x, &actual) in sink.fb.iter().enumerate().skip(x0).take(2) {
                let mut byte = 0u8;
                for y in 0..8 {
                    if (x + y) % 2 == 0 {
                        byte |= 1 << y;
                    }
                }
                assert_eq!(actual, byte, "mismatch at col {x}");
            }
        }
    }
}
