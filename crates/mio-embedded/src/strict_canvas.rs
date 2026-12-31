//! Host-test strict [`Canvas`] wrapper that detects out-of-bounds draws and
//! unexpected duplicate opaque writes.
//!
//! Only compiled when the `std` feature is enabled so embedded `#![no_std]`
//! targets incur zero code size or test dependencies.

use std::fmt;

use crate::IRect;
use crate::pixel::Color;
use crate::surface::{Canvas, unpack_alpha_sample};

/// Category of [`Canvas`] call associated with a recorded violation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrawOpKind {
    Clear,
    SetPixel,
    BlendPixel,
    BlendAlphaMask,
    BlendAlphaMaskClipped,
    FillRect,
    DrawHline,
    DrawVline,
    StrokeRect,
    DrawBar,
    DrawBitmap1bpp,
}

/// Kind of invariant violation detected by [`StrictCanvas`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViolationKind {
    /// A direct pixel write targeted coordinates outside `clip_rect()`.
    OutOfBounds,
    /// An opaque pixel was written more than once without an allowed clear/rule.
    DuplicateOpaqueWrite,
}

/// First violation recorded by [`StrictCanvas`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StrictViolation {
    /// Zero-based sequence number of the [`Canvas`] call.
    pub op_index: usize,
    /// Physical X coordinate of the offending pixel.
    pub x: i32,
    /// Physical Y coordinate of the offending pixel.
    pub y: i32,
    /// Violation classification.
    pub kind: ViolationKind,
    /// [`Canvas`] method category that triggered the violation.
    pub op: DrawOpKind,
}

impl fmt::Display for StrictViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "strict canvas violation {:?} in {:?} at op #{} ({}, {})",
            self.kind, self.op, self.op_index, self.x, self.y
        )
    }
}

/// Configurable overdraw and clipping rules for [`StrictCanvas`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverdrawPolicy {
    /// Allow [`Canvas::clear`] to reset previously written opaque pixels.
    pub allow_clear_overwrite: bool,
    /// Allow alpha-blended writes over already-written opaque pixels.
    pub allow_blend_overdraw: bool,
}

impl Default for OverdrawPolicy {
    fn default() -> Self {
        Self {
            allow_clear_overwrite: true,
            allow_blend_overdraw: true,
        }
    }
}

/// Pre-clip request and post-clip write counters collected by [`StrictCanvas`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StrictStats {
    /// Number of [`Canvas`] calls observed since creation or last reset.
    pub op_count: usize,
    /// Total pixel writes requested before clipping to `clip_rect()`.
    pub requested_writes: u64,
    /// Total pixel writes that fell inside `clip_rect()`.
    pub actual_writes: u64,
    /// Total pixel requests discarded by clipping.
    pub clipped_writes: u64,
    /// Post-clip opaque pixel writes.
    pub opaque_writes: u64,
    /// Post-clip non-zero-alpha blended pixel writes.
    pub blend_writes: u64,
}

/// Host-test wrapper around any [`Canvas`] that records pre-clip requests,
/// post-clip actual writes, and the first illegal draw violation.
pub struct StrictCanvas<C: Canvas> {
    inner: C,
    bounds: IRect,
    written: Vec<bool>,
    policy: OverdrawPolicy,
    first_violation: Option<StrictViolation>,
    stats: StrictStats,
}

impl<C: Canvas> StrictCanvas<C> {
    /// Wraps `inner` using [`OverdrawPolicy::default()`].
    pub fn new(inner: C) -> Self {
        Self::with_policy(inner, OverdrawPolicy::default())
    }

    /// Wraps `inner` with an explicit [`OverdrawPolicy`].
    pub fn with_policy(inner: C, policy: OverdrawPolicy) -> Self {
        let bounds = inner.clip_rect();
        let len = (bounds.width().max(0) as usize).saturating_mul(bounds.height().max(0) as usize);
        Self {
            inner,
            bounds,
            written: vec![false; len],
            policy,
            first_violation: None,
            stats: StrictStats::default(),
        }
    }

    /// Returns the active [`OverdrawPolicy`].
    #[inline]
    pub fn policy(&self) -> OverdrawPolicy {
        self.policy
    }

    /// Replaces the active [`OverdrawPolicy`].
    #[inline]
    pub fn set_policy(&mut self, policy: OverdrawPolicy) {
        self.policy = policy;
    }

    /// Returns a shared reference to the wrapped [`Canvas`].
    #[inline]
    pub fn inner(&self) -> &C {
        &self.inner
    }

    /// Returns a mutable reference to the wrapped [`Canvas`].
    #[inline]
    pub fn inner_mut(&mut self) -> &mut C {
        &mut self.inner
    }

    /// Consumes the wrapper and returns the underlying [`Canvas`].
    #[inline]
    pub fn into_inner(self) -> C {
        self.inner
    }

    /// Returns the first recorded violation, if any.
    #[inline]
    pub fn first_violation(&self) -> Option<StrictViolation> {
        self.first_violation
    }

    /// Returns the collected pre-clip and post-clip statistics.
    #[inline]
    pub fn stats(&self) -> StrictStats {
        self.stats
    }

    /// Resets write tracking, statistics, and any recorded violation.
    pub fn reset_tracking(&mut self) {
        self.written.fill(false);
        self.first_violation = None;
        self.stats = StrictStats::default();
    }

    /// Panics with violation details if any illegal write was recorded.
    pub fn assert_clean(&self) {
        if let Some(v) = self.first_violation {
            panic!("{v}");
        }
    }

    #[inline]
    fn next_op_index(&mut self) -> usize {
        let idx = self.stats.op_count;
        self.stats.op_count = self.stats.op_count.saturating_add(1);
        idx
    }

    #[inline]
    fn record_violation(&mut self, op_index: usize, op: DrawOpKind, x: i32, y: i32, kind: ViolationKind) {
        if self.first_violation.is_none() {
            self.first_violation = Some(StrictViolation {
                op_index,
                x,
                y,
                kind,
                op,
            });
        }
    }

    #[inline]
    fn pixel_index(&self, x: i32, y: i32) -> Option<usize> {
        if !self.bounds.contains(x, y) {
            return None;
        }
        let w = self.bounds.width() as usize;
        let dx = (x - self.bounds.x0) as usize;
        let dy = (y - self.bounds.y0) as usize;
        Some(dy * w + dx)
    }

    fn record_opaque_write(&mut self, op_index: usize, op: DrawOpKind, x: i32, y: i32) {
        let Some(idx) = self.pixel_index(x, y) else {
            self.record_violation(op_index, op, x, y, ViolationKind::OutOfBounds);
            return;
        };
        if self.written[idx] {
            self.record_violation(op_index, op, x, y, ViolationKind::DuplicateOpaqueWrite);
        } else {
            self.written[idx] = true;
        }
        self.stats.actual_writes = self.stats.actual_writes.saturating_add(1);
        self.stats.opaque_writes = self.stats.opaque_writes.saturating_add(1);
    }

    fn record_blend_write(&mut self, op_index: usize, op: DrawOpKind, x: i32, y: i32, alpha: u8) {
        if alpha == 0 {
            return;
        }
        let Some(idx) = self.pixel_index(x, y) else {
            self.record_violation(op_index, op, x, y, ViolationKind::OutOfBounds);
            return;
        };
        if !self.policy.allow_blend_overdraw && self.written[idx] {
            self.record_violation(op_index, op, x, y, ViolationKind::DuplicateOpaqueWrite);
        }
        self.stats.actual_writes = self.stats.actual_writes.saturating_add(1);
        self.stats.blend_writes = self.stats.blend_writes.saturating_add(1);
    }

    fn record_clipped_rect_opaque(&mut self, op_index: usize, op: DrawOpKind, rect: IRect) {
        let requested = (rect.width().max(0) as u64).saturating_mul(rect.height().max(0) as u64);
        let clipped = rect.intersect(self.bounds);
        let actual = (clipped.width().max(0) as u64).saturating_mul(clipped.height().max(0) as u64);
        self.stats.requested_writes = self.stats.requested_writes.saturating_add(requested);
        self.stats.clipped_writes = self
            .stats
            .clipped_writes
            .saturating_add(requested.saturating_sub(actual));
        if clipped.is_empty() {
            return;
        }
        for y in clipped.y0..clipped.y1 {
            for x in clipped.x0..clipped.x1 {
                self.record_opaque_write(op_index, op, x, y);
            }
        }
    }
}

impl<C: Canvas> Canvas for StrictCanvas<C> {
    fn clip_rect(&self) -> IRect {
        self.bounds
    }

    fn clear(&mut self, color: Color) {
        let op_index = self.next_op_index();
        let total = self.written.len() as u64;
        self.stats.requested_writes = self.stats.requested_writes.saturating_add(total);
        self.stats.actual_writes = self.stats.actual_writes.saturating_add(total);
        self.stats.opaque_writes = self.stats.opaque_writes.saturating_add(total);
        if self.policy.allow_clear_overwrite {
            self.written.fill(false);
        } else {
            let w = self.bounds.width();
            for (idx, written) in self.written.iter_mut().enumerate() {
                let x = self.bounds.x0 + (idx as i32 % w);
                let y = self.bounds.y0 + (idx as i32 / w);
                if *written {
                    if self.first_violation.is_none() {
                        self.first_violation = Some(StrictViolation {
                            op_index,
                            x,
                            y,
                            kind: ViolationKind::DuplicateOpaqueWrite,
                            op: DrawOpKind::Clear,
                        });
                    }
                } else {
                    *written = true;
                }
            }
        }
        self.inner.clear(color);
    }

    fn set_pixel(&mut self, x: i32, y: i32, color: Color) {
        let op_index = self.next_op_index();
        self.stats.requested_writes = self.stats.requested_writes.saturating_add(1);
        if !self.bounds.contains(x, y) {
            self.stats.clipped_writes = self.stats.clipped_writes.saturating_add(1);
        }
        self.record_opaque_write(op_index, DrawOpKind::SetPixel, x, y);
        self.inner.set_pixel(x, y, color);
    }

    fn blend_pixel(&mut self, x: i32, y: i32, fg: Color, alpha: u8) {
        let op_index = self.next_op_index();
        if alpha > 0 {
            self.stats.requested_writes = self.stats.requested_writes.saturating_add(1);
            if !self.bounds.contains(x, y) {
                self.stats.clipped_writes = self.stats.clipped_writes.saturating_add(1);
            }
            self.record_blend_write(op_index, DrawOpKind::BlendPixel, x, y, alpha);
        }
        self.inner.blend_pixel(x, y, fg, alpha);
    }

    fn blend_alpha_mask(
        &mut self,
        pos: (i32, i32),
        width: usize,
        height: usize,
        bpp: u8,
        packed: &[u8],
        fg: Color,
    ) {
        let op_index = self.next_op_index();
        if width > 0
            && height > 0
            && let (Ok(w), Ok(h)) = (i32::try_from(width), i32::try_from(height))
        {
            let rect = IRect::new(pos.0, pos.1, w, h);
            let target = rect.intersect(self.bounds);
            for row in 0..height {
                let py = pos.1.saturating_add(row as i32);
                let row_base = row.saturating_mul(width);
                for col in 0..width {
                    let px = pos.0.saturating_add(col as i32);
                    let alpha = unpack_alpha_sample(packed, row_base + col, bpp);
                    if alpha == 0 {
                        continue;
                    }
                    self.stats.requested_writes = self.stats.requested_writes.saturating_add(1);
                    if target.contains(px, py) {
                        self.record_blend_write(op_index, DrawOpKind::BlendAlphaMask, px, py, alpha);
                    } else {
                        self.stats.clipped_writes = self.stats.clipped_writes.saturating_add(1);
                    }
                }
            }
        }
        self.inner.blend_alpha_mask(pos, width, height, bpp, packed, fg);
    }

    fn blend_alpha_mask_clipped(
        &mut self,
        pos: (i32, i32),
        width: usize,
        height: usize,
        bpp: u8,
        packed: &[u8],
        fg: Color,
        clip: IRect,
    ) {
        let op_index = self.next_op_index();
        if width > 0
            && height > 0
            && let (Ok(w), Ok(h)) = (i32::try_from(width), i32::try_from(height))
        {
            let rect = IRect::new(pos.0, pos.1, w, h);
            let target = rect.intersect(self.bounds).intersect(clip);
            for row in 0..height {
                let py = pos.1.saturating_add(row as i32);
                let row_base = row.saturating_mul(width);
                for col in 0..width {
                    let px = pos.0.saturating_add(col as i32);
                    let alpha = unpack_alpha_sample(packed, row_base + col, bpp);
                    if alpha == 0 {
                        continue;
                    }
                    self.stats.requested_writes = self.stats.requested_writes.saturating_add(1);
                    if target.contains(px, py) {
                        self.record_blend_write(
                            op_index,
                            DrawOpKind::BlendAlphaMaskClipped,
                            px,
                            py,
                            alpha,
                        );
                    } else {
                        self.stats.clipped_writes = self.stats.clipped_writes.saturating_add(1);
                    }
                }
            }
        }
        self.inner
            .blend_alpha_mask_clipped(pos, width, height, bpp, packed, fg, clip);
    }

    fn fill_rect(&mut self, rect: IRect, color: Color) {
        let op_index = self.next_op_index();
        self.record_clipped_rect_opaque(op_index, DrawOpKind::FillRect, rect);
        self.inner.fill_rect(rect, color);
    }

    fn draw_hline(&mut self, x: i32, y: i32, w: i32, color: Color) {
        let op_index = self.next_op_index();
        if w > 0 {
            self.record_clipped_rect_opaque(op_index, DrawOpKind::DrawHline, IRect::new(x, y, w, 1));
        }
        self.inner.draw_hline(x, y, w, color);
    }

    fn draw_vline(&mut self, x: i32, y: i32, h: i32, color: Color) {
        let op_index = self.next_op_index();
        if h > 0 {
            self.record_clipped_rect_opaque(op_index, DrawOpKind::DrawVline, IRect::new(x, y, 1, h));
        }
        self.inner.draw_vline(x, y, h, color);
    }

    fn stroke_rect(&mut self, rect: IRect, thickness: i32, color: Color) {
        let op_index = self.next_op_index();
        if !rect.is_empty() && thickness > 0 {
            let t = thickness.min(rect.width()).min(rect.height());
            self.record_clipped_rect_opaque(
                op_index,
                DrawOpKind::StrokeRect,
                IRect::new(rect.x0, rect.y0, rect.width(), t),
            );
            self.record_clipped_rect_opaque(
                op_index,
                DrawOpKind::StrokeRect,
                IRect::new(rect.x0, rect.y1 - t, rect.width(), t),
            );
            let inner_h = rect.height() - 2 * t;
            if inner_h > 0 {
                self.record_clipped_rect_opaque(
                    op_index,
                    DrawOpKind::StrokeRect,
                    IRect::new(rect.x0, rect.y0 + t, t, inner_h),
                );
                self.record_clipped_rect_opaque(
                    op_index,
                    DrawOpKind::StrokeRect,
                    IRect::new(rect.x1 - t, rect.y0 + t, t, inner_h),
                );
            }
        }
        self.inner.stroke_rect(rect, thickness, color);
    }

    fn draw_bar(&mut self, rect: IRect, filled_px: u32, fg: Color, bg: Color) {
        let op_index = self.next_op_index();
        if !rect.is_empty() {
            let split = rect.x0.saturating_add_unsigned(filled_px).min(rect.x1);
            if split > rect.x0 {
                self.record_clipped_rect_opaque(
                    op_index,
                    DrawOpKind::DrawBar,
                    IRect {
                        x0: rect.x0,
                        y0: rect.y0,
                        x1: split,
                        y1: rect.y1,
                    },
                );
            }
            if split < rect.x1 {
                self.record_clipped_rect_opaque(
                    op_index,
                    DrawOpKind::DrawBar,
                    IRect {
                        x0: split,
                        y0: rect.y0,
                        x1: rect.x1,
                        y1: rect.y1,
                    },
                );
            }
        }
        self.inner.draw_bar(rect, filled_px, fg, bg);
    }

    fn draw_bitmap_1bpp(&mut self, rect: IRect, data: &[u8], fg: Color, bg: Option<Color>) {
        let op_index = self.next_op_index();
        if !rect.is_empty() {
            let stride = (rect.width() as usize).div_ceil(8);
            let target = rect.intersect(self.bounds);
            for py in rect.y0..rect.y1 {
                let row_idx = (py - rect.y0) as usize;
                let row_start = row_idx * stride;
                for px in rect.x0..rect.x1 {
                    let col_idx = (px - rect.x0) as usize;
                    let byte_idx = row_start + (col_idx >> 3);
                    if byte_idx >= data.len() {
                        continue;
                    }
                    let bit = (data[byte_idx] >> (7 - (col_idx & 7))) & 1;
                    if bit != 0 || bg.is_some() {
                        self.stats.requested_writes = self.stats.requested_writes.saturating_add(1);
                        if target.contains(px, py) {
                            self.record_opaque_write(op_index, DrawOpKind::DrawBitmap1bpp, px, py);
                        } else {
                            self.stats.clipped_writes = self.stats.clipped_writes.saturating_add(1);
                        }
                    }
                }
            }
        }
        self.inner.draw_bitmap_1bpp(rect, data, fg, bg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pixel::Rgb565;
    use crate::surface::StripBuffer;

    fn make_strip(w: i32, h: i32) -> (IRect, Vec<Rgb565>) {
        let rect = IRect::new(0, 0, w, h);
        let buf = vec![Rgb565(0); (w * h) as usize];
        (rect, buf)
    }

    #[test]
    fn detects_first_out_of_bounds_set_pixel() {
        let (rect, mut buf) = make_strip(8, 8);
        let strip = StripBuffer::new(rect, &mut buf).unwrap();
        let mut strict = StrictCanvas::new(strip);

        strict.set_pixel(0, 0, Color::WHITE);
        strict.set_pixel(8, 3, Color::rgb(255, 0, 0));
        strict.set_pixel(-1, 2, Color::rgb(0, 0, 255));

        let v = strict.first_violation().expect("expected OOB violation");
        assert_eq!(v.op_index, 1);
        assert_eq!((v.x, v.y), (8, 3));
        assert_eq!(v.kind, ViolationKind::OutOfBounds);
        assert_eq!(v.op, DrawOpKind::SetPixel);
        assert_eq!(strict.stats().requested_writes, 3);
        assert_eq!(strict.stats().actual_writes, 1);
        assert_eq!(strict.stats().clipped_writes, 2);
    }

    #[test]
    fn detects_duplicate_opaque_write_and_records_first_only() {
        let (rect, mut buf) = make_strip(8, 8);
        let strip = StripBuffer::new(rect, &mut buf).unwrap();
        let mut strict = StrictCanvas::new(strip);

        strict.fill_rect(IRect::new(1, 1, 3, 2), Color::WHITE);
        strict.fill_rect(IRect::new(2, 1, 2, 2), Color::rgb(255, 0, 0));
        strict.set_pixel(1, 1, Color::rgb(0, 0, 255));

        let v = strict.first_violation().expect("expected duplicate write");
        assert_eq!(v.op_index, 1);
        assert_eq!((v.x, v.y), (2, 1));
        assert_eq!(v.kind, ViolationKind::DuplicateOpaqueWrite);
        assert_eq!(v.op, DrawOpKind::FillRect);
    }

    #[test]
    fn allows_blend_overdraw_and_clipped_primitives_by_default() {
        let (rect, mut buf) = make_strip(8, 8);
        let strip = StripBuffer::new(rect, &mut buf).unwrap();
        let mut strict = StrictCanvas::new(strip);

        // Partially out-of-bounds primitive is legally clipped.
        strict.fill_rect(IRect::new(-2, 0, 4, 2), Color::WHITE);
        // Legal alpha blend on top of already-written opaque pixels.
        strict.blend_pixel(0, 0, Color::rgb(255, 0, 0), 128);
        // Zero-alpha blend is ignored.
        strict.blend_pixel(10, 10, Color::rgb(0, 0, 255), 0);

        strict.assert_clean();
        let stats = strict.stats();
        assert_eq!(stats.requested_writes, 9);
        assert_eq!(stats.actual_writes, 5);
        assert_eq!(stats.clipped_writes, 4);
        assert_eq!(stats.opaque_writes, 4);
        assert_eq!(stats.blend_writes, 1);
    }

    #[test]
    fn clear_respects_policy_flag() {
        let (rect, mut buf) = make_strip(4, 4);
        let strip = StripBuffer::new(rect, &mut buf).unwrap();
        let mut strict = StrictCanvas::new(strip);

        strict.set_pixel(0, 0, Color::WHITE);
        strict.clear(Color::BLACK);
        strict.set_pixel(0, 0, Color::rgb(255, 0, 0));
        strict.assert_clean();

        strict.set_policy(OverdrawPolicy {
            allow_clear_overwrite: false,
            allow_blend_overdraw: false,
        });
        strict.clear(Color::BLACK);
        let v = strict.first_violation().expect("expected disallowed clear overwrite");
        assert_eq!(v.op, DrawOpKind::Clear);
        assert_eq!(v.kind, ViolationKind::DuplicateOpaqueWrite);
        assert_eq!((v.x, v.y), (0, 0));
    }
}
