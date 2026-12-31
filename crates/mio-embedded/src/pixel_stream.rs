//! One-shot streaming crop for contiguous pixel iterators.
//!
//! Unlike random-access strided slice views, this module consumes a single-pass
//! iterator in row-major order without buffering the full image. Each row
//! explicitly skips its left prefix and right suffix using `src_width` as the
//! row stride so subsequent rows stay aligned after horizontal clipping.

/// Clipping rectangle over a row-major contiguous pixel stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamClip {
    /// Source image width (row stride in pixels).
    pub src_width: usize,
    /// Source image height (row count).
    pub src_height: usize,
    /// First visible column in source coordinates.
    pub crop_x: usize,
    /// First visible row in source coordinates.
    pub crop_y: usize,
    /// Requested visible width in pixels.
    pub crop_width: usize,
    /// Requested visible height in pixels.
    pub crop_height: usize,
}

impl StreamClip {
    /// Creates a new stream clip specification.
    ///
    /// Out-of-bounds crop regions are clamped to `src_width` and `src_height`
    /// when computing visible dimensions and row skips.
    #[inline]
    pub const fn new(
        src_width: usize,
        src_height: usize,
        crop_x: usize,
        crop_y: usize,
        crop_width: usize,
        crop_height: usize,
    ) -> Self {
        Self {
            src_width,
            src_height,
            crop_x,
            crop_y,
            crop_width,
            crop_height,
        }
    }

    /// Clamped starting column in source coordinates.
    #[inline]
    pub const fn clamped_x(&self) -> usize {
        if self.crop_x < self.src_width {
            self.crop_x
        } else {
            self.src_width
        }
    }

    /// Clamped starting row in source coordinates.
    #[inline]
    pub const fn clamped_y(&self) -> usize {
        if self.crop_y < self.src_height {
            self.crop_y
        } else {
            self.src_height
        }
    }

    /// Clamped visible width in pixels.
    #[inline]
    pub const fn visible_width(&self) -> usize {
        let max_w = self.src_width - self.clamped_x();
        if self.crop_width < max_w {
            self.crop_width
        } else {
            max_w
        }
    }

    /// Clamped visible height in rows.
    #[inline]
    pub const fn visible_height(&self) -> usize {
        let max_h = self.src_height - self.clamped_y();
        if self.crop_height < max_h {
            self.crop_height
        } else {
            max_h
        }
    }

    /// Number of complete source rows skipped before the first visible row.
    #[inline]
    pub const fn skipped_head_rows(&self) -> usize {
        self.clamped_y()
    }

    /// Number of pixels skipped at the start of every visible row.
    #[inline]
    pub const fn row_prefix(&self) -> usize {
        self.clamped_x()
    }

    /// Number of pixels skipped at the end of every visible row before the next row.
    #[inline]
    pub const fn row_suffix(&self) -> usize {
        self.src_width - (self.clamped_x() + self.visible_width())
    }

    /// Returns `true` when the clamped visible region has zero width or zero height.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.visible_width() == 0 || self.visible_height() == 0
    }
}

/// Completion state of a streamed clip pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamStatus {
    /// All clamped visible pixels were delivered.
    Complete,
    /// The input iterator ended before all clamped visible pixels were delivered.
    Truncated {
        /// Number of complete visible rows delivered before EOF.
        delivered_rows: usize,
        /// Total visible pixels delivered before EOF.
        delivered_pixels: usize,
    },
}

/// Consumption and delivery summary returned after streaming a clipped pixel iterator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamReport {
    /// Whether the visible region finished completely or hit early EOF.
    pub status: StreamStatus,
    /// Total number of items pulled from the source iterator (`Some(_)`).
    pub consumed: usize,
    /// Number of complete visible rows delivered.
    pub delivered_rows: usize,
    /// Total number of visible pixels delivered to the callback.
    pub delivered_pixels: usize,
    /// Extra items discarded after the visible region when draining trailing input.
    pub trailing_skipped: usize,
}

impl StreamReport {
    /// Returns `true` when all visible pixels were delivered.
    #[inline]
    pub const fn is_complete(&self) -> bool {
        matches!(self.status, StreamStatus::Complete)
    }

    /// Returns `true` when the iterator ended before the visible region completed.
    #[inline]
    pub const fn is_truncated(&self) -> bool {
        matches!(self.status, StreamStatus::Truncated { .. })
    }
}

/// Streams a row-major contiguous pixel iterator through `clip`, invoking
/// `on_pixel(vis_x, vis_y, pixel)` for each visible pixel without buffering.
///
/// Stops as soon as the last visible pixel is delivered (does not consume the
/// final row's suffix or trailing rows). Use [`for_each_clipped_row_drain`] if
/// trailing input must also be consumed and counted.
pub fn for_each_clipped_row<I, T, F>(iter: I, clip: StreamClip, on_pixel: F) -> StreamReport
where
    I: IntoIterator<Item = T>,
    F: FnMut(usize, usize, T),
{
    stream_clipped_row_inner(iter.into_iter(), clip, on_pixel, false)
}

/// Same as [`for_each_clipped_row`], but also drains any remaining items in the
/// iterator after the visible region completes and records them in
/// [`StreamReport::trailing_skipped`].
pub fn for_each_clipped_row_drain<I, T, F>(iter: I, clip: StreamClip, on_pixel: F) -> StreamReport
where
    I: IntoIterator<Item = T>,
    F: FnMut(usize, usize, T),
{
    stream_clipped_row_inner(iter.into_iter(), clip, on_pixel, true)
}

fn stream_clipped_row_inner<I, T, F>(
    mut iter: I,
    clip: StreamClip,
    mut on_pixel: F,
    drain_trailing: bool,
) -> StreamReport
where
    I: Iterator<Item = T>,
    F: FnMut(usize, usize, T),
{
    let vis_w = clip.visible_width();
    let vis_h = clip.visible_height();

    if vis_w == 0 || vis_h == 0 {
        let mut trailing_skipped = 0usize;
        if drain_trailing {
            while iter.next().is_some() {
                trailing_skipped += 1;
            }
        }
        return StreamReport {
            status: StreamStatus::Complete,
            consumed: trailing_skipped,
            delivered_rows: 0,
            delivered_pixels: 0,
            trailing_skipped,
        };
    }

    let mut consumed = 0usize;
    let mut delivered_rows = 0usize;
    let mut delivered_pixels = 0usize;

    let head_skip = clip.skipped_head_rows().saturating_mul(clip.src_width);
    for _ in 0..head_skip {
        if iter.next().is_none() {
            return StreamReport {
                status: StreamStatus::Truncated {
                    delivered_rows,
                    delivered_pixels,
                },
                consumed,
                delivered_rows,
                delivered_pixels,
                trailing_skipped: 0,
            };
        }
        consumed += 1;
    }

    let prefix = clip.row_prefix();
    let suffix = clip.row_suffix();

    for vis_y in 0..vis_h {
        for _ in 0..prefix {
            if iter.next().is_none() {
                return StreamReport {
                    status: StreamStatus::Truncated {
                        delivered_rows,
                        delivered_pixels,
                    },
                    consumed,
                    delivered_rows,
                    delivered_pixels,
                    trailing_skipped: 0,
                };
            }
            consumed += 1;
        }

        for vis_x in 0..vis_w {
            let Some(px) = iter.next() else {
                return StreamReport {
                    status: StreamStatus::Truncated {
                        delivered_rows,
                        delivered_pixels,
                    },
                    consumed,
                    delivered_rows,
                    delivered_pixels,
                    trailing_skipped: 0,
                };
            };
            consumed += 1;
            on_pixel(vis_x, vis_y, px);
            delivered_pixels += 1;
        }

        delivered_rows += 1;

        if vis_y + 1 < vis_h {
            for _ in 0..suffix {
                if iter.next().is_none() {
                    return StreamReport {
                        status: StreamStatus::Truncated {
                            delivered_rows,
                            delivered_pixels,
                        },
                        consumed,
                        delivered_rows,
                        delivered_pixels,
                        trailing_skipped: 0,
                    };
                }
                consumed += 1;
            }
        }
    }

    let mut trailing_skipped = 0usize;
    if drain_trailing {
        while iter.next().is_some() {
            trailing_skipped += 1;
            consumed += 1;
        }
    }

    StreamReport {
        status: StreamStatus::Complete,
        consumed,
        delivered_rows,
        delivered_pixels,
        trailing_skipped,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn five_column_crop_matches_full_decode_then_crop() {
        // 5x4 image with unique pixel IDs: row * 10 + col.
        let src_w = 5;
        let src_h = 4;
        let full: [u16; 20] = [
            0, 1, 2, 3, 4, // row 0 (skipped)
            10, 11, 12, 13, 14, // row 1 -> keep [11, 12, 13]
            20, 21, 22, 23, 24, // row 2 -> keep [21, 22, 23]
            30, 31, 32, 33, 34, // row 3 -> keep [31, 32, 33]
        ];

        // Crop off left edge (x=1), right edge (w=3 of 5), and first row (y=1).
        let clip = StreamClip::new(src_w, src_h, 1, 1, 3, 3);
        let mut streamed = [(0usize, 0usize, 0u16); 9];
        let mut idx = 0;

        let report = for_each_clipped_row(full.iter().copied(), clip, |x, y, px| {
            streamed[idx] = (x, y, px);
            idx += 1;
        });

        let expected = [
            (0, 0, 11),
            (1, 0, 12),
            (2, 0, 13),
            (0, 1, 21),
            (1, 1, 22),
            (2, 1, 23),
            (0, 2, 31),
            (1, 2, 32),
            (2, 2, 33),
        ];

        assert_eq!(streamed, expected);
        assert!(report.is_complete());
        assert_eq!(report.delivered_rows, 3);
        assert_eq!(report.delivered_pixels, 9);
        // 5 (row 0) + 1+3+1 (row 1) + 1+3+1 (row 2) + 1+3 (row 3) = 19
        assert_eq!(report.consumed, 19);
        assert_eq!(report.trailing_skipped, 0);
    }

    #[test]
    fn drain_counts_trailing_pixels() {
        let clip = StreamClip::new(5, 4, 1, 1, 3, 2);
        let data = 0u16..25; // 5 extra items beyond 5x4
        let mut count = 0usize;

        let report = for_each_clipped_row_drain(data, clip, |_, _, _| {
            count += 1;
        });

        assert!(report.is_complete());
        assert_eq!(count, 6);
        assert_eq!(report.delivered_rows, 2);
        assert_eq!(report.delivered_pixels, 6);
        // 5 (row 0) + 5 (row 1) + 1+3 (row 2 prefix + visible) = 14 consumed before drain
        // 25 - 14 = 11 trailing skipped (row 2 suffix + row 3 + 5 extra)
        assert_eq!(report.consumed, 25);
        assert_eq!(report.trailing_skipped, 11);
    }

    #[test]
    fn truncated_input_reports_early_eof() {
        let clip = StreamClip::new(5, 4, 1, 1, 3, 3);
        // Only 12 items: row 0 (5) + row 1 (5) + row 2 prefix (1) + row 2 first visible (1)
        let report = for_each_clipped_row(0u16..12, clip, |_, _, _| {});

        assert!(report.is_truncated());
        assert_eq!(
            report.status,
            StreamStatus::Truncated {
                delivered_rows: 1,
                delivered_pixels: 4,
            }
        );
        assert_eq!(report.consumed, 12);
        assert_eq!(report.delivered_rows, 1);
        assert_eq!(report.delivered_pixels, 4);
    }

    #[test]
    fn zero_width_and_out_of_bounds_clip_consume_nothing() {
        let clip_zero_w = StreamClip::new(0, 4, 0, 0, 0, 4);
        assert!(clip_zero_w.is_empty());
        let report = for_each_clipped_row(0u16..10, clip_zero_w, |_, _, _| {
            panic!("callback must not be called for zero-width clip");
        });
        assert!(report.is_complete());
        assert_eq!(report.consumed, 0);
        assert_eq!(report.delivered_rows, 0);
        assert_eq!(report.delivered_pixels, 0);

        let clip_oob = StreamClip::new(5, 4, 5, 0, 2, 2);
        assert!(clip_oob.is_empty());
        let report_oob = for_each_clipped_row(0u16..20, clip_oob, |_, _, _| {
            panic!("callback must not be called for out-of-bounds clip");
        });
        assert!(report_oob.is_complete());
        assert_eq!(report_oob.consumed, 0);
    }
}
