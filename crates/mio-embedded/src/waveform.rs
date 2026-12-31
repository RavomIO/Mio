//! Fixed-capacity ring buffer and column min/max downsampling for real-time sensor waveforms.
//!
//! Designed for `#![no_std]` and zero-heap environments:
//! - [`WaveformRing`] stores `N` `i16` samples inline with O(1) push and wrap-around.
//! - [`ColumnMinMax`] aggregates the minimum and maximum sample per display column so
//!   single-point spikes are preserved even when downsampling thousands of points.
//! - [`WaveformMode`] distinguishes full-scroll vs. sweep-line dirty rectangles.
//! - [`draw_waveform_columns`] renders column min/max spans directly onto any [`Canvas`].

use crate::IRect;
use crate::pixel::Color;
use crate::surface::Canvas;

/// Aggregated minimum and maximum sample values for a single display column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ColumnMinMax {
    pub min: i16,
    pub max: i16,
}

/// Refresh strategy for a real-time waveform plot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum WaveformMode {
    /// Scrolling chart: new samples shift the entire trace, so the whole plot area is dirty.
    Scroll,
    /// Fixed sweep-line chart: new samples overwrite at an advancing cursor column.
    Sweep,
}

impl WaveformMode {
    /// Returns the dirty rectangle to redraw for the given plot bounds and cursor movement.
    ///
    /// - For [`WaveformMode::Scroll`], returns the full `plot` rectangle (or `None` if empty).
    /// - For [`WaveformMode::Sweep`], returns only the column band spanning `[old_cursor, new_cursor)`
    ///   modulo `plot.width()`, or the full `plot` if the delta covers the entire width or wraps.
    pub fn damage_rect(self, plot: IRect, old_cursor: usize, new_cursor: usize) -> Option<IRect> {
        if plot.is_empty() {
            return None;
        }
        match self {
            Self::Scroll => Some(plot),
            Self::Sweep => {
                let width = plot.width() as usize;
                let delta = new_cursor.saturating_sub(old_cursor);
                if delta == 0 {
                    return None;
                }
                if delta >= width {
                    return Some(plot);
                }
                let start = old_cursor % width;
                let end = start + delta;
                if end <= width {
                    Some(IRect {
                        x0: plot.x0 + start as i32,
                        y0: plot.y0,
                        x1: plot.x0 + end as i32,
                        y1: plot.y1,
                    })
                } else {
                    // Wrapped past the right edge: conservatively dirty the full plot.
                    Some(plot)
                }
            }
        }
    }
}

/// Per-frame access and RAM statistics returned by downsampling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct WaveformStats {
    pub samples_visited: usize,
    pub columns_written: usize,
    pub ring_ram_bytes: usize,
}

/// Fixed-capacity ring buffer of `i16` waveform samples with zero heap allocation.
#[derive(Debug, Clone)]
pub struct WaveformRing<const N: usize> {
    buf: [i16; N],
    head: usize,
    len: usize,
}

impl<const N: usize> Default for WaveformRing<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> WaveformRing<N> {
    /// Creates an empty ring buffer with capacity `N`.
    pub const fn new() -> Self {
        Self {
            buf: [0; N],
            head: 0,
            len: 0,
        }
    }

    /// Returns the fixed sample capacity `N`.
    #[inline]
    pub const fn capacity(&self) -> usize {
        N
    }

    /// Returns the number of valid samples currently stored (`0..=N`).
    #[inline]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when no samples are stored.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns `true` when the ring buffer is at full capacity `N`.
    #[inline]
    pub const fn is_full(&self) -> bool {
        self.len == N
    }

    /// Returns the next physical write slot index (`0..N`).
    #[inline]
    pub const fn head(&self) -> usize {
        self.head
    }

    /// Clears all valid samples without deallocating.
    #[inline]
    pub fn clear(&mut self) {
        self.head = 0;
        self.len = 0;
    }

    /// Pushes a single sample, overwriting the oldest sample when full.
    ///
    /// Returns the physical slot index written (`0..N`). For `N == 0`, returns `0`.
    #[inline]
    pub fn push(&mut self, sample: i16) -> usize {
        if N == 0 {
            return 0;
        }
        let slot = self.head;
        self.buf[slot] = sample;
        self.head = (self.head + 1) % N;
        if self.len < N {
            self.len += 1;
        }
        slot
    }

    /// Pushes all samples from a slice in order.
    #[inline]
    pub fn push_slice(&mut self, samples: &[i16]) {
        for &s in samples {
            self.push(s);
        }
    }

    /// Returns the sample at `logical_index` (`0` = oldest, `len - 1` = newest).
    #[inline]
    pub fn get(&self, logical_index: usize) -> Option<i16> {
        if logical_index >= self.len || N == 0 {
            return None;
        }
        let start = if self.len == N { self.head } else { 0 };
        let idx = (start + logical_index) % N;
        Some(self.buf[idx])
    }

    /// Computes the `(min, max)` value range across all valid samples, or `None` if empty.
    pub fn value_range(&self) -> Option<(i16, i16)> {
        if self.len == 0 || N == 0 {
            return None;
        }
        let first = self.get(0)?;
        let mut min = first;
        let mut max = first;
        for i in 1..self.len {
            if let Some(v) = self.get(i) {
                if v < min {
                    min = v;
                }
                if v > max {
                    max = v;
                }
            }
        }
        Some((min, max))
    }

    /// Downsamples all valid samples into per-column min/max buckets written to `out`.
    ///
    /// Visits each valid sample at most once (single pass) and preserves single-point spikes.
    /// Returns [`WaveformStats`] describing samples visited, columns written, and ring RAM size.
    pub fn downsample_columns(&self, width: usize, out: &mut [ColumnMinMax]) -> WaveformStats {
        let cols = width.min(out.len());
        let ring_ram_bytes = core::mem::size_of::<Self>();
        if self.len == 0 || cols == 0 || N == 0 {
            return WaveformStats {
                samples_visited: 0,
                columns_written: 0,
                ring_ram_bytes,
            };
        }

        let start = if self.len == N { self.head } else { 0 };
        let len = self.len;

        // If fewer samples than columns, emit one column per sample with exact value.
        if len <= cols {
            for (c, slot) in out.iter_mut().enumerate().take(len) {
                let v = self.buf[(start + c) % N];
                *slot = ColumnMinMax { min: v, max: v };
            }
            return WaveformStats {
                samples_visited: len,
                columns_written: len,
                ring_ram_bytes,
            };
        }

        // Partition `len` samples evenly across `cols` columns in a single pass.
        for (c, slot) in out.iter_mut().enumerate().take(cols) {
            let s0 = c * len / cols;
            let s1 = (c + 1) * len / cols;
            let first = self.buf[(start + s0) % N];
            let mut min = first;
            let mut max = first;
            for i in (s0 + 1)..s1 {
                let v = self.buf[(start + i) % N];
                if v < min {
                    min = v;
                }
                if v > max {
                    max = v;
                }
            }
            *slot = ColumnMinMax { min, max };
        }

        WaveformStats {
            samples_visited: len,
            columns_written: cols,
            ring_ram_bytes,
        }
    }
}

/// Maps a sample value `v` in `[y_min, y_max]` to a pixel row inside `plot`.
///
/// When `y_min == y_max`, returns the vertical center row of `plot`.
#[inline]
fn map_sample_to_y(v: i16, y_min: i16, y_max: i16, plot: IRect) -> i32 {
    let h = plot.height();
    if h <= 1 || y_min == y_max {
        return plot.y0 + (h - 1).max(0) / 2;
    }
    let lo = y_min as i64;
    let hi = y_max as i64;
    let clamped = (v as i64).clamp(lo, hi);
    let span = hi - lo;
    let offset = (hi - clamped) * (h as i64 - 1) / span;
    plot.y0 + offset as i32
}

/// Draws downsampled column min/max spans onto `canvas` inside `plot`.
///
/// Returns the number of columns actually drawn.
pub fn draw_waveform_columns<C: Canvas + ?Sized>(
    canvas: &mut C,
    plot: IRect,
    columns: &[ColumnMinMax],
    y_min: i16,
    y_max: i16,
    color: Color,
) -> usize {
    if plot.is_empty() || columns.is_empty() {
        return 0;
    }
    let cols = columns.len().min(plot.width() as usize);
    let (lo, hi) = if y_min <= y_max {
        (y_min, y_max)
    } else {
        (y_max, y_min)
    };
    for (i, col) in columns.iter().enumerate().take(cols) {
        let y_top = map_sample_to_y(col.max, lo, hi, plot);
        let y_bot = map_sample_to_y(col.min, lo, hi, plot);
        let span_h = (y_bot - y_top + 1).max(1);
        canvas.fill_rect(
            IRect::new(plot.x0 + i as i32, y_top, 1, span_h),
            color,
        );
    }
    cols
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_equal_range() {
        let mut ring = WaveformRing::<16>::new();
        assert!(ring.is_empty());
        assert_eq!(ring.value_range(), None);
        let mut out = [ColumnMinMax::default(); 8];
        let stats = ring.downsample_columns(8, &mut out);
        assert_eq!(stats.samples_visited, 0);
        assert_eq!(stats.columns_written, 0);

        // Equal range samples should all map to the center row without panic.
        ring.push_slice(&[42; 8]);
        assert_eq!(ring.value_range(), Some((42, 42)));
        let stats = ring.downsample_columns(4, &mut out);
        assert_eq!(stats.columns_written, 4);
        assert_eq!(stats.samples_visited, 8);
        for col in &out[..4] {
            assert_eq!(*col, ColumnMinMax { min: 42, max: 42 });
        }
        let plot = IRect::new(0, 10, 4, 21);
        assert_eq!(map_sample_to_y(42, 42, 42, plot), 20);
    }

    #[test]
    fn wrap_around_preserves_order() {
        let mut ring = WaveformRing::<4>::new();
        ring.push_slice(&[1, 2, 3, 4, 5, 6]);
        assert!(ring.is_full());
        assert_eq!(ring.len(), 4);
        assert_eq!(ring.get(0), Some(3));
        assert_eq!(ring.get(1), Some(4));
        assert_eq!(ring.get(2), Some(5));
        assert_eq!(ring.get(3), Some(6));
        assert_eq!(ring.get(4), None);
        assert_eq!(ring.head(), 2);
    }

    #[test]
    fn ten_thousand_points_single_spike_preserved() {
        const N: usize = 10_000;
        const COLS: usize = 128;
        let mut ring = WaveformRing::<N>::new();
        for i in 0..N {
            let v = if i == 5432 { 30_000 } else if i == 1234 { -25_000 } else { (i % 100) as i16 };
            ring.push(v);
        }
        assert_eq!(ring.len(), N);

        let mut out = [ColumnMinMax::default(); COLS];
        let stats = ring.downsample_columns(COLS, &mut out);
        assert_eq!(stats.samples_visited, N);
        assert_eq!(stats.columns_written, COLS);
        assert!(stats.ring_ram_bytes >= N * core::mem::size_of::<i16>());

        let global_min = out.iter().map(|c| c.min).min().unwrap();
        let global_max = out.iter().map(|c| c.max).max().unwrap();
        assert_eq!(global_min, -25_000);
        assert_eq!(global_max, 30_000);
    }

    #[test]
    fn damage_rect_scroll_vs_sweep() {
        let plot = IRect::new(10, 20, 100, 40);
        assert_eq!(WaveformMode::Scroll.damage_rect(plot, 5, 8), Some(plot));
        assert_eq!(
            WaveformMode::Sweep.damage_rect(plot, 5, 8),
            Some(IRect {
                x0: 15,
                y0: 20,
                x1: 18,
                y1: 60,
            })
        );
        assert_eq!(WaveformMode::Sweep.damage_rect(plot, 5, 5), None);
        // Wrapped across right edge falls back to full plot.
        assert_eq!(WaveformMode::Sweep.damage_rect(plot, 98, 102), Some(plot));
        // Delta >= width falls back to full plot.
        assert_eq!(WaveformMode::Sweep.damage_rect(plot, 0, 100), Some(plot));
    }
}
