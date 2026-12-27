//! Integer motion primitives for strip renderers. All storage belongs to the caller.
use core::ops::Range;

use crate::{DamageList, FixedEasing, IRect, Rgb565, StripBuffer};

/// Blend encoded RGB565 channels, 0 = source, 256 or more = destination.
#[inline]
pub fn mix_rgb565(a: Rgb565, b: Rgb565, phase: u32) -> Rgb565 {
    let phase = phase.min(256);
    let channel =
        |mask| (((a.0 as u32 & mask) * (256 - phase) + (b.0 as u32 & mask) * phase) >> 8) & mask;
    Rgb565((channel(0xf800) | channel(0x07e0) | channel(0x1f)) as u16)
}

/// Evaluate pure-integer Q16 easing into blend phase `0..=256`.
///
/// Exact `0` at `elapsed == 0`, exact `256` at `duration == 0 || elapsed >= duration`,
/// non-decreasing, and strictly `< 256` while `elapsed < duration`.
#[inline]
fn eval_q16_phase(easing: FixedEasing, elapsed: u64, duration: u64) -> u32 {
    if duration == 0 || elapsed >= duration {
        return 256;
    }
    if elapsed == 0 {
        return 0;
    }
    let t_q16 = ((elapsed << 16) / duration) as u32;
    let eased_q16 = easing.at(t_q16);
    ((eased_q16 + 128) >> 8).min(255)
}

/// Reversible integer-eased pixel-diff fader. Observe the initial image before calling `begin`.
///
/// Supports configurable [`FixedEasing`] curves, asymmetric per-transition durations via
/// [`Self::begin_with_duration`], optional zero-initial-lag stepping, and capture-phase
/// flush deferral via [`Self::can_defer_flush`]. Time and period use the same caller-defined
/// ticks. No internal allocation.
pub struct RasterFade<B> {
    bounds: IRect,
    cache: B,
    area: usize,
    damage: DamageList<1>,
    capturing: bool,
    primed: bool,
    default_duration: u32,
    duration: u32,
    period: u32,
    easing: FixedEasing,
    zero_initial_lag: bool,
    start: u64,
    last: u64,
    phase: u32,
}

impl<B: AsMut<[Rgb565]> + AsRef<[Rgb565]>> RasterFade<B> {
    /// Needs two packed frames. Returns `None` for an empty region or insufficient budget.
    pub fn new(bounds: IRect, mut cache: B, duration: u32, period: u32) -> Option<Self> {
        if bounds.is_empty() {
            return None;
        }
        let area = (bounds.width() as usize).checked_mul(bounds.height() as usize)?;
        cache
            .as_mut()
            .get_mut(..area.checked_mul(2)?)?
            .fill(Rgb565(0));
        Some(Self {
            bounds,
            cache,
            area,
            damage: DamageList::new(),
            capturing: false,
            primed: false,
            default_duration: duration,
            duration,
            period,
            easing: FixedEasing::EaseOut,
            zero_initial_lag: false,
            start: 0,
            last: 0,
            phase: 256,
        })
    }

    /// Configures the pure-integer Q16 easing curve (defaults to [`FixedEasing::EaseOut`]).
    #[inline]
    #[must_use]
    pub fn with_easing(mut self, easing: FixedEasing) -> Self {
        self.easing = easing;
        self
    }

    /// Updates the pure-integer Q16 easing curve.
    #[inline]
    pub fn set_easing(&mut self, easing: FixedEasing) {
        self.easing = easing;
    }

    /// Enables or disables zero-initial-lag stepping (defaults to `false`).
    ///
    /// When enabled, the first `next(now, false)` call immediately after capture advances
    /// by `lead = period` instead of stalling for one period at `phase = 0`.
    #[inline]
    #[must_use]
    pub fn with_zero_initial_lag(mut self, enabled: bool) -> Self {
        self.zero_initial_lag = enabled;
        self
    }

    /// Updates the zero-initial-lag stepping mode.
    #[inline]
    pub fn set_zero_initial_lag(&mut self, enabled: bool) {
        self.zero_initial_lag = enabled;
    }

    #[inline]
    pub fn active(&self) -> bool {
        !self.damage.is_empty()
    }

    /// Current blend phase in `0..=256`.
    #[inline]
    pub fn phase(&self) -> u32 {
        self.phase
    }

    /// Active transition duration in caller-defined ticks.
    #[inline]
    pub fn duration(&self) -> u32 {
        self.duration
    }

    /// Returns `true` when `rect` lies completely inside the primed fade bounds during
    /// target capture, allowing the display driver to skip flushing unchanged pixels before
    /// the immediately following `next(now, false)` emits frame 1.
    #[inline]
    pub fn can_defer_flush(&self, rect: IRect) -> bool {
        self.capturing && self.primed && !rect.is_empty() && self.bounds.intersect(rect) == rect
    }

    #[inline]
    fn offset_in(bounds: IRect, x: i32, y: i32) -> usize {
        (y - bounds.y0) as usize * bounds.width() as usize + (x - bounds.x0) as usize
    }

    #[inline]
    fn offset(&self, x: i32, y: i32) -> usize {
        Self::offset_in(self.bounds, x, y)
    }

    /// Freeze the visible pixels, including an unfinished previous transition, using the
    /// default duration passed to [`Self::new`].
    pub fn begin(&mut self) {
        self.begin_with_duration(self.default_duration);
    }

    /// Freeze the visible pixels and override the active transition duration (e.g. for
    /// asymmetric press vs release feedback).
    pub fn begin_with_duration(&mut self, duration: u32) {
        self.duration = duration;
        if self.capturing {
            return;
        }
        if let Some(r) = self.damage.union_bounds() {
            let bounds = self.bounds;
            let phase = self.phase;
            let (a, b) = self.cache.as_mut().split_at_mut(self.area);
            for y in r.y0..r.y1 {
                let start = Self::offset_in(bounds, r.x0, y);
                for i in start..start + r.width() as usize {
                    a[i] = mix_rgb565(a[i], b[i], phase);
                }
            }
        }
        self.capturing = true;
        self.phase = 0;
    }

    /// Capture rendered targets and replace them with the currently visible blend.
    pub fn observe_strip(&mut self, strip: &mut StripBuffer<'_, Rgb565>) {
        let r = strip.rect();
        if self.bounds.intersect(r).is_empty() {
            return;
        }
        for (i, row) in strip
            .pixels_mut()
            .chunks_exact_mut(r.width() as usize)
            .enumerate()
        {
            self.observe(r.x0, r.y0 + i as i32, row);
        }
    }

    pub fn observe(&mut self, x: i32, y: i32, pixels: &mut [Rgb565]) {
        let row = self
            .bounds
            .intersect(IRect::new(x, y, pixels.len() as i32, 1));
        if row.is_empty() {
            return;
        }
        let pos = self.offset(row.x0, y);
        let skip = (row.x0 - x) as usize;
        let n = row.width() as usize;
        let src = &mut pixels[skip..skip + n];
        let (a, b) = self.cache.as_mut().split_at_mut(self.area);
        let (a, b) = (&mut a[pos..pos + n], &mut b[pos..pos + n]);
        if !self.capturing && self.damage.is_empty() {
            a.copy_from_slice(src);
            b.copy_from_slice(src);
            self.primed = true;
            return;
        }
        for (i, p) in src.iter_mut().enumerate() {
            let px = row.x0 + i as i32;
            if self.capturing && *p != b[i] {
                self.damage.push(IRect::new(px, y, 1, 1));
            }
            b[i] = *p;
            if self
                .damage
                .union_bounds()
                .is_some_and(|r| r.contains(px, y))
            {
                *p = mix_rgb565(a[i], b[i], self.phase);
            } else {
                a[i] = b[i];
            }
        }
    }

    /// End capture and advance once. Repaint the returned rectangle using [`Self::line`].
    pub fn next(&mut self, now: u64, finish: bool) -> Option<IRect> {
        let first_tick = self.capturing;
        if self.capturing {
            self.capturing = false;
            self.start = now;
            self.last = now;
        }
        let r = self.damage.union_bounds()?;
        let duration = self.duration as u64;
        let lead = if self.zero_initial_lag {
            self.period as u64
        } else {
            0
        };
        let elapsed = if first_tick {
            lead
        } else {
            now.saturating_sub(self.start).saturating_add(lead)
        };
        let phase = if finish || duration == 0 || elapsed >= duration {
            256
        } else {
            if !(first_tick && self.zero_initial_lag)
                && now.saturating_sub(self.last) < self.period as u64
            {
                return None;
            }
            eval_q16_phase(self.easing, elapsed, duration)
        };
        self.last = now;
        if phase == self.phase {
            return None;
        }
        self.phase = phase;
        if phase == 256 {
            self.damage.clear();
            let bounds = self.bounds;
            let (a, b) = self.cache.as_mut().split_at_mut(self.area);
            for y in r.y0..r.y1 {
                let start = Self::offset_in(bounds, r.x0, y);
                let row = start..start + r.width() as usize;
                a[row.clone()].copy_from_slice(&b[row]);
            }
        }
        Some(r)
    }

    /// Write one in-bounds span of the current frame.
    pub fn line(&self, x: i32, y: i32, dst: &mut [Rgb565]) {
        assert!(self.bounds.contains(x, y) && dst.len() <= (self.bounds.x1 - x) as usize);
        let start = self.offset(x, y);
        let (a, b) = self.cache.as_ref().split_at(self.area);
        for (i, p) in dst.iter_mut().enumerate() {
            *p = mix_rgb565(a[start + i], b[start + i], self.phase);
        }
    }
}

/// Zero-heap pixel-diff crossfade between two `width × height` RGB565 frames.
///
/// The caller provides backing storage `B` with at least `2 * width * height` pixels
/// (first half = `from`, second half = `to`). Only the tight bounding box of pixels
/// where `from != to` is reported as dirty, unchanged pixels bypass [`mix_rgb565`], and
/// mid-flight retargeting bakes the current blend in place without visual jumps.
pub struct DiffCrossfade<B> {
    width: usize,
    height: usize,
    area: usize,
    cache: B,
    duration: u32,
    period: u32,
    easing: FixedEasing,
    zero_initial_lag: bool,
    dirty_bounds: Option<IRect>,
    started: bool,
    start: u64,
    last: u64,
    phase: u32,
}

impl<B: AsMut<[Rgb565]> + AsRef<[Rgb565]>> DiffCrossfade<B> {
    /// Creates a crossfader for a `width × height` logical canvas backed by `cache`.
    ///
    /// Returns `None` if either dimension is `0`, exceeds `i32::MAX`, or `cache` has fewer
    /// than `2 * width * height` pixels.
    pub fn new(
        width: usize,
        height: usize,
        mut cache: B,
        duration: u32,
        period: u32,
    ) -> Option<Self> {
        if width == 0 || height == 0 || width > i32::MAX as usize || height > i32::MAX as usize {
            return None;
        }
        let area = width.checked_mul(height)?;
        cache
            .as_mut()
            .get_mut(..area.checked_mul(2)?)?
            .fill(Rgb565(0));
        Some(Self {
            width,
            height,
            area,
            cache,
            duration,
            period,
            easing: FixedEasing::CubicOut,
            zero_initial_lag: false,
            dirty_bounds: None,
            started: false,
            start: 0,
            last: 0,
            phase: 256,
        })
    }

    /// Configures the pure-integer Q16 easing curve (defaults to [`FixedEasing::CubicOut`]).
    #[inline]
    #[must_use]
    pub fn with_easing(mut self, easing: FixedEasing) -> Self {
        self.easing = easing;
        self
    }

    /// Updates the pure-integer Q16 easing curve.
    #[inline]
    pub fn set_easing(&mut self, easing: FixedEasing) {
        self.easing = easing;
    }

    /// Enables or disables zero-initial-lag stepping (defaults to `false`).
    #[inline]
    #[must_use]
    pub fn with_zero_initial_lag(mut self, enabled: bool) -> Self {
        self.zero_initial_lag = enabled;
        self
    }

    /// Updates the zero-initial-lag stepping mode.
    #[inline]
    pub fn set_zero_initial_lag(&mut self, enabled: bool) {
        self.zero_initial_lag = enabled;
    }

    /// Updates the transition duration in caller-defined ticks.
    #[inline]
    pub fn set_duration(&mut self, duration: u32) {
        self.duration = duration;
    }

    /// Logical canvas width in pixels.
    #[inline]
    pub fn width(&self) -> usize {
        self.width
    }

    /// Logical canvas height in pixels.
    #[inline]
    pub fn height(&self) -> usize {
        self.height
    }

    /// Returns `true` while a diff crossfade is active.
    #[inline]
    pub fn active(&self) -> bool {
        self.dirty_bounds.is_some()
    }

    /// Tight bounding box of differing pixels (`None` when settled or identical).
    #[inline]
    pub fn dirty_bounds(&self) -> Option<IRect> {
        self.dirty_bounds
    }

    /// Current blend phase in `0..=256`.
    #[inline]
    pub fn phase(&self) -> u32 {
        self.phase
    }

    /// Current transition duration in caller-defined ticks.
    #[inline]
    pub fn duration(&self) -> u32 {
        self.duration
    }

    /// Target frame slice (`width * height` pixels).
    #[inline]
    pub fn target(&self) -> &[Rgb565] {
        &self.cache.as_ref()[self.area..self.area * 2]
    }

    /// Resets both `from` and `to` frames to `frame` in a settled state (`active() == false`).
    ///
    /// Returns `false` if `frame.len() != width * height`.
    pub fn reset(&mut self, frame: &[Rgb565]) -> bool {
        if frame.len() != self.area {
            return false;
        }
        let (a, b) = self.cache.as_mut().split_at_mut(self.area);
        a[..self.area].copy_from_slice(frame);
        b[..self.area].copy_from_slice(frame);
        self.dirty_bounds = None;
        self.started = false;
        self.phase = 256;
        true
    }

    fn compute_diff_bounds(width: usize, height: usize, a: &[Rgb565], b: &[Rgb565]) -> Option<IRect> {
        let mut x0 = width;
        let mut y0 = height;
        let mut x1 = 0usize;
        let mut y1 = 0usize;
        for y in 0..height {
            let row = y * width;
            for x in 0..width {
                if a[row + x] != b[row + x] {
                    x0 = x0.min(x);
                    y0 = y0.min(y);
                    x1 = x1.max(x + 1);
                    y1 = y1.max(y + 1);
                }
            }
        }
        (x0 < x1).then(|| {
            IRect::new(
                x0 as i32,
                y0 as i32,
                (x1 - x0) as i32,
                (y1 - y0) as i32,
            )
        })
    }

    /// Starts a fresh crossfade explicitly from `from` to `to`.
    ///
    /// Returns the tight `dirty_bounds` over pixels where `from != to`, or `None` if slice
    /// lengths do not match `width * height` or both frames are identical.
    pub fn begin(&mut self, from: &[Rgb565], to: &[Rgb565]) -> Option<IRect> {
        if from.len() != self.area || to.len() != self.area {
            return None;
        }
        let (a, b) = self.cache.as_mut().split_at_mut(self.area);
        a[..self.area].copy_from_slice(from);
        b[..self.area].copy_from_slice(to);
        self.dirty_bounds = Self::compute_diff_bounds(self.width, self.height, from, to);
        self.started = false;
        self.phase = if self.dirty_bounds.is_some() { 0 } else { 256 };
        self.dirty_bounds
    }

    /// Retargets to a new `to` frame, baking the currently visible blend in place into `from`
    /// if a transition is already in flight (zero visual jump).
    ///
    /// Returns the tight `dirty_bounds` over pixels differing from the currently visible frame,
    /// or `None` if `to.len() != width * height` or the new target matches what is already shown.
    pub fn retarget(&mut self, to: &[Rgb565]) -> Option<IRect> {
        if to.len() != self.area {
            return None;
        }
        let width = self.width;
        let height = self.height;
        let area = self.area;
        let phase = self.phase;
        let prev_dirty = self.dirty_bounds;
        let (a, b) = self.cache.as_mut().split_at_mut(area);
        let (a, b) = (&mut a[..area], &mut b[..area]);

        if let Some(r) = prev_dirty {
            if phase >= 256 {
                for y in r.y0..r.y1 {
                    let start = y as usize * width + r.x0 as usize;
                    let row = start..start + r.width() as usize;
                    a[row.clone()].copy_from_slice(&b[row]);
                }
            } else if phase > 0 {
                for y in r.y0..r.y1 {
                    let start = y as usize * width + r.x0 as usize;
                    for i in start..start + r.width() as usize {
                        if a[i] != b[i] {
                            a[i] = mix_rgb565(a[i], b[i], phase);
                        }
                    }
                }
            }
        }

        b.copy_from_slice(to);
        self.dirty_bounds = Self::compute_diff_bounds(width, height, a, b);
        self.started = false;
        self.phase = if self.dirty_bounds.is_some() { 0 } else { 256 };
        self.dirty_bounds
    }

    /// Advances the crossfade to `now` (or snaps to completion when `finish == true`).
    ///
    /// Returns `Some(dirty_bounds)` when the visual phase changed and needs repainting.
    pub fn step(&mut self, now: u64, finish: bool) -> Option<IRect> {
        let r = self.dirty_bounds?;
        let first_tick = !self.started;
        if first_tick {
            self.started = true;
            self.start = now;
            self.last = now;
        }
        let duration = self.duration as u64;
        let lead = if self.zero_initial_lag {
            self.period as u64
        } else {
            0
        };
        let elapsed = if first_tick {
            lead
        } else {
            now.saturating_sub(self.start).saturating_add(lead)
        };
        let phase = if finish || duration == 0 || elapsed >= duration {
            256
        } else {
            if !(first_tick && self.zero_initial_lag)
                && now.saturating_sub(self.last) < self.period as u64
            {
                return None;
            }
            eval_q16_phase(self.easing, elapsed, duration)
        };
        self.last = now;
        if phase == self.phase {
            return None;
        }
        self.phase = phase;
        if phase == 256 {
            self.dirty_bounds = None;
            let width = self.width;
            let (a, b) = self.cache.as_mut().split_at_mut(self.area);
            for y in r.y0..r.y1 {
                let start = y as usize * width + r.x0 as usize;
                let row = start..start + r.width() as usize;
                a[row.clone()].copy_from_slice(&b[row]);
            }
        }
        Some(r)
    }

    /// Samples one blended logical pixel at `(x, y)`, bypassing [`mix_rgb565`] when unchanged.
    #[inline]
    pub fn sample_pixel(&self, x: usize, y: usize) -> Rgb565 {
        assert!(x < self.width && y < self.height);
        let idx = y * self.width + x;
        let (a, b) = self.cache.as_ref().split_at(self.area);
        let from = a[idx];
        let to = b[idx];
        if from == to || self.phase >= 256 {
            to
        } else if self.phase == 0 {
            from
        } else {
            mix_rgb565(from, to, self.phase)
        }
    }

    /// Blends logical row `y` across `x_range` into `dst`, only mixing pixels where `from != to`.
    pub fn blend_row(&self, y: usize, x_range: Range<usize>, dst: &mut [Rgb565]) {
        assert!(y < self.height && x_range.start <= x_range.end && x_range.end <= self.width);
        let len = x_range.end - x_range.start;
        assert!(dst.len() >= len);
        let start = y * self.width + x_range.start;
        let (a, b) = self.cache.as_ref().split_at(self.area);
        let from_row = &a[start..start + len];
        let to_row = &b[start..start + len];
        let out = &mut dst[..len];
        if self.phase >= 256 || self.dirty_bounds.is_none() {
            out.copy_from_slice(to_row);
            return;
        }
        if self.phase == 0 {
            out.copy_from_slice(from_row);
            return;
        }
        let phase = self.phase;
        for ((dst_px, &from), &to) in out.iter_mut().zip(from_row).zip(to_row) {
            *dst_px = if from == to {
                to
            } else {
                mix_rgb565(from, to, phase)
            };
        }
    }
}

/// Outward circular difference in half-pixel units. No tile cache required.
pub struct CircularReveal {
    x: i32,
    y: i32,
    bounds: IRect,
    max: i32,
}
impl CircularReveal {
    /// Reject empty or oversized viewports to keep squared distances in i32.
    pub fn new((x, y): (i32, i32), bounds: IRect) -> Option<Self> {
        if !bounds.contains(x, y) {
            return None;
        }
        let dx = x.abs_diff(bounds.x0).max(x.abs_diff(bounds.x1));
        let dy = y.abs_diff(bounds.y0).max(y.abs_diff(bounds.y1));
        if dx > 16384 || dy > 16384 {
            return None;
        }
        let (dx, dy) = (dx * 2 - 1, dy * 2 - 1);
        let max = (dx * dx + dy * dy - 1).isqrt() as i32 + 1;
        Some(Self { x, y, bounds, max })
    }
    pub fn radius(&self, permille: u16) -> i32 {
        (self.max * permille.min(1000) as i32 + 500) / 1000
    }
    fn half(&self, r: i32, y: i32) -> i32 {
        let d = r * r - (2 * (y - self.y) + 1).pow(2);
        if d <= 0 {
            0
        } else {
            ((d as u32).isqrt() as i32 + 1) / 2
        }
    }
    /// Emit clipped single-row spans for (from, to], in thousandths. Stale steps do nothing.
    pub fn ring(&self, from: u16, to: u16, mut emit: impl FnMut(IRect)) {
        let (inner, outer) = (self.radius(from), self.radius(to));
        if outer <= inner {
            return;
        }
        for y in self.bounds.y0..self.bounds.y1 {
            let (a, b) = (self.half(inner, y), self.half(outer, y));
            if b <= a {
                continue;
            }
            let mut span = |l: i32, r: i32| {
                let l = self.x.saturating_add(l).max(self.bounds.x0);
                let r = self.x.saturating_add(r).min(self.bounds.x1);
                if r > l {
                    emit(IRect::new(l, y, r - l, 1));
                }
            };
            if a == 0 {
                span(-b, b);
            } else {
                span(-b, -a);
                span(a, b);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_clipping_reversal_and_zero_duration() {
        let r = IRect::new(3, 2, 2, 1);
        let black = Rgb565(0);
        let white = Rgb565(0xffff);
        assert!(RasterFade::new(r, [black; 3], 100, 1).is_none());
        let mut f = RasterFade::new(r, [black; 4], 100, 1).unwrap();
        let mut row = [white; 3];
        f.begin();
        f.observe_strip(&mut StripBuffer::new(IRect::new(2, 2, 3, 1), &mut row).unwrap());
        assert_eq!(row, [white, black, black]);
        assert_eq!(f.next(10, false), None);
        assert_eq!(f.next(60, false), Some(r));
        f.line(3, 2, &mut row[1..]);
        assert_eq!(row[1], Rgb565(0xbdf7));
        f.begin();
        let mut back = [black; 2];
        f.observe(3, 2, &mut back);
        assert_eq!(back, row[1..]);
        assert_eq!(f.next(61, true), Some(r));
        f.line(3, 2, &mut back);
        assert_eq!(back, [black; 2]);
        let mut instant = RasterFade::new(r, [black; 4], 0, 10).unwrap();
        instant.begin();
        instant.observe(3, 2, &mut [white]);
        assert_eq!(instant.next(0, false), Some(IRect::new(3, 2, 1, 1)));
        assert!(!instant.active());
    }

    #[test]
    fn q16_phase_monotone_and_bounded_until_duration() {
        let d = 100_000u64;
        for easing in [
            FixedEasing::Linear,
            FixedEasing::EaseIn,
            FixedEasing::EaseOut,
            FixedEasing::EaseInOut,
            FixedEasing::CubicOut,
        ] {
            assert_eq!(eval_q16_phase(easing, 0, d), 0);
            assert_eq!(eval_q16_phase(easing, d, d), 256);
            assert_eq!(eval_q16_phase(easing, d + 50, d), 256);
            assert_eq!(eval_q16_phase(easing, 0, 0), 256);
            let mut prev = 0;
            for t in (1..d).step_by(997) {
                let p = eval_q16_phase(easing, t, d);
                assert!(p >= prev, "{easing:?} non-monotone at t={t}: {p} < {prev}");
                assert!(p < 256, "{easing:?} prematurely hit 256 at t={t}");
                prev = p;
            }
            assert!(eval_q16_phase(easing, d - 1, d) < 256);
        }
        // CubicOut at 25% elapsed: 1 - 0.75^3 = 0.578125 -> 148 / 256.
        assert_eq!(eval_q16_phase(FixedEasing::CubicOut, d / 4, d), 148);
    }

    #[test]
    fn raster_fade_asymmetric_cubic_out_and_zero_initial_lag() {
        const PRESS_US: u32 = 50_000;
        const RELEASE_US: u32 = 155_000;
        const DEFAULT_US: u32 = 55_000;
        const PERIOD_US: u32 = 8_000;

        let dock = IRect::new(10, 20, 4, 2);
        let black = Rgb565(0);
        let white = Rgb565(0xffff);
        let mut f = RasterFade::new(dock, [black; 16], DEFAULT_US, PERIOD_US)
            .unwrap()
            .with_easing(FixedEasing::CubicOut)
            .with_zero_initial_lag(true);

        // Press: 50 ms asymmetric duration with immediate first-frame blend.
        let mut px = [white];
        f.begin_with_duration(PRESS_US);
        assert_eq!(f.duration(), PRESS_US);
        f.observe(11, 20, &mut px);
        assert_eq!(px[0], black);
        assert_eq!(f.next(0, false), Some(IRect::new(11, 20, 1, 1)));
        let press_first = f.phase();
        assert!(
            (96..=112).contains(&press_first),
            "expected ~41% initial press phase, got {press_first}/256"
        );
        assert!(f.active());

        // Throttled within period, then completes cleanly at PRESS_US - PERIOD_US.
        assert_eq!(f.next(PERIOD_US as u64 - 1, false), None);
        assert_eq!(
            f.next((PRESS_US - PERIOD_US) as u64, false),
            Some(IRect::new(11, 20, 1, 1))
        );
        assert_eq!(f.phase(), 256);
        assert!(!f.active());
        f.line(11, 20, &mut px);
        assert_eq!(px[0], white);

        // Release: 155 ms duration starts gentler and is still active at 50 ms.
        f.begin_with_duration(RELEASE_US);
        assert_eq!(f.duration(), RELEASE_US);
        px[0] = black;
        f.observe(11, 20, &mut px);
        assert_eq!(px[0], white);
        assert_eq!(f.next(100_000, false), Some(IRect::new(11, 20, 1, 1)));
        let release_first = f.phase();
        assert!(release_first >= 32 && release_first < press_first);
        assert_eq!(
            f.next(100_000 + PRESS_US as u64, false),
            Some(IRect::new(11, 20, 1, 1))
        );
        assert!(f.active());
        assert_eq!(
            f.next(100_000 + (RELEASE_US - PERIOD_US) as u64, false),
            Some(IRect::new(11, 20, 1, 1))
        );
        assert!(!f.active());
        f.line(11, 20, &mut px);
        assert_eq!(px[0], black);

        // Default begin() restores the duration passed to new().
        f.begin();
        assert_eq!(f.duration(), DEFAULT_US);

        // set_easing & set_zero_initial_lag round-trip cleanly.
        f.set_easing(FixedEasing::Linear);
        f.set_zero_initial_lag(false);
        px[0] = white;
        f.observe(11, 20, &mut px);
        assert_eq!(f.next(200_000, false), None);
    }

    #[test]
    fn raster_fade_can_defer_flush_and_mid_flight_reversal() {
        let dock = IRect::new(10, 20, 8, 6);
        let sub = IRect::new(12, 21, 4, 3);
        let spanning = IRect::new(8, 20, 12, 6);
        let black = Rgb565(0);
        let white = Rgb565(0xffff);
        let mut f = RasterFade::new(dock, [black; 96], 100, 10)
            .unwrap()
            .with_easing(FixedEasing::CubicOut)
            .with_zero_initial_lag(true);

        // Unprimed: never defer even during capture.
        f.begin();
        assert!(!f.can_defer_flush(sub));
        assert_eq!(f.next(0, false), None);

        // Prime with an idle observation.
        let mut row = [Rgb565(0x1234); 4];
        f.observe(10, 20, &mut row);
        assert!(!f.can_defer_flush(sub));

        // Capturing + primed: contained non-empty rects defer; empty or spanning rects do not.
        f.begin_with_duration(50);
        assert!(f.can_defer_flush(sub));
        assert!(f.can_defer_flush(dock));
        assert!(!f.can_defer_flush(spanning));
        assert!(!f.can_defer_flush(IRect::EMPTY));

        let mut target = [white];
        f.observe(12, 21, &mut target);
        assert_eq!(f.next(100, false), Some(IRect::new(12, 21, 1, 1)));
        assert!(!f.can_defer_flush(sub));

        // Capture mid-flight visible pixel and reverse back to black without jump.
        let mut mid = [black];
        f.line(12, 21, &mut mid);
        assert_ne!(mid[0], black);
        assert_ne!(mid[0], white);

        f.begin_with_duration(150);
        let mut observed = [black];
        f.observe(12, 21, &mut observed);
        assert_eq!(observed[0], mid[0], "mid-flight reversal must not jump");
        assert_eq!(f.next(110, false), Some(IRect::new(12, 21, 1, 1)));
        let mut stepped = [white];
        f.line(12, 21, &mut stepped);
        assert!(stepped[0].0 < mid[0].0);

        // Forced finish aligns exactly with target endpoint.
        assert_eq!(f.next(115, true), Some(IRect::new(12, 21, 1, 1)));
        f.line(12, 21, &mut stepped);
        assert_eq!(stepped[0], black);
        assert!(!f.active());
    }

    #[test]
    fn diff_crossfade_tight_bounds_noop_retarget_and_zero_duration() {
        let bg = Rgb565(0x1082);
        let fg = Rgb565(0xf800);
        let alt = Rgb565(0x07e0);

        // Reject invalid dimensions or undersized cache.
        assert!(DiffCrossfade::new(0, 4, [bg; 32], 100, 10).is_none());
        assert!(DiffCrossfade::new(4, 4, [bg; 31], 100, 10).is_none());

        let mut cf = DiffCrossfade::new(6, 5, [bg; 60], 100, 10).unwrap();
        let frame_a = [bg; 30];
        assert!(cf.reset(&frame_a));
        assert!(!cf.active());

        // Unchanged image -> no-op (dirty_bounds == None).
        assert_eq!(cf.retarget(&frame_a), None);
        assert!(!cf.active());
        assert_eq!(cf.step(0, false), None);

        // Change only pixels in (2, 1)..(5, 4) -> tight dirty_bounds.
        let idx = |x: usize, y: usize| y * 6 + x;
        let mut frame_b = frame_a;
        frame_b[idx(2, 1)] = fg;
        frame_b[idx(4, 3)] = fg;
        let expected_dirty = IRect::new(2, 1, 3, 3);
        assert_eq!(cf.begin(&frame_a, &frame_b), Some(expected_dirty));
        assert!(cf.active());
        assert_eq!(cf.dirty_bounds(), Some(expected_dirty));
        assert_eq!(cf.phase(), 0);
        assert_eq!(cf.sample_pixel(2, 1), bg);

        // Advance halfway: verify row blending skips unchanged pixels and mixes changed pixels.
        assert_eq!(cf.step(10, false), None);
        assert_eq!(cf.step(40, false), Some(expected_dirty));
        let mid_phase = cf.phase();
        assert!(mid_phase > 0 && mid_phase < 256);
        let expected_mid = mix_rgb565(bg, fg, mid_phase);
        assert_eq!(cf.sample_pixel(2, 1), expected_mid);
        assert_eq!(cf.sample_pixel(0, 0), bg);

        let mut row_out = [Rgb565(0); 6];
        cf.blend_row(1, 0..6, &mut row_out);
        assert_eq!(row_out, [bg, bg, expected_mid, bg, bg, bg]);

        // Mid-flight interruption: bake current blended pixel into `from` before retargeting.
        let mut frame_c = frame_a;
        frame_c[idx(2, 1)] = alt;
        frame_c[idx(1, 0)] = alt;
        // (3, 4) was partially blended toward `fg`, now returns to `bg`, so it stays dirty too!
        let retarget_dirty = cf.retarget(&frame_c).unwrap();
        assert_eq!(retarget_dirty, IRect::new(1, 0, 4, 4));
        assert_eq!(cf.phase(), 0);
        // Zero visual jump at phase 0: pixels match exact pre-interrupt blended state.
        assert_eq!(cf.sample_pixel(2, 1), expected_mid);
        assert_eq!(cf.sample_pixel(4, 3), expected_mid);
        assert_eq!(cf.sample_pixel(1, 0), bg);

        // Complete transition and verify exact endpoint alignment across every pixel.
        assert_eq!(cf.step(50, false), None);
        assert_eq!(cf.step(150, false), Some(retarget_dirty));
        assert_eq!(cf.phase(), 256);
        assert!(!cf.active());
        assert_eq!(cf.dirty_bounds(), None);
        for y in 0..5 {
            cf.blend_row(y, 0..6, &mut row_out);
            assert_eq!(row_out, frame_c[y * 6..(y + 1) * 6]);
        }

        // Zero-duration instant snap.
        let mut instant = DiffCrossfade::new(2, 2, [bg; 8], 0, 10)
            .unwrap()
            .with_easing(FixedEasing::Linear);
        let src = [bg; 4];
        let mut dst = [bg; 4];
        dst[3] = fg;
        assert_eq!(instant.begin(&src, &dst), Some(IRect::new(1, 1, 1, 1)));
        assert_eq!(instant.step(0, false), Some(IRect::new(1, 1, 1, 1)));
        assert!(!instant.active());
        assert_eq!(instant.phase(), 256);
        assert_eq!(instant.sample_pixel(1, 1), fg);
    }

    #[test]
    fn skipped_rings_cover_offset_view_once() {
        let r = IRect::new(-3, 4, 7, 5);
        let c = CircularReveal::new((-3, 4), r).unwrap();
        let mut hits = [0; 35];
        for (a, b) in [(0, 350), (350, 350), (350, 100), (350, 1000)] {
            c.ring(a, b, |s| {
                assert_eq!(s.intersect(r), s);
                for x in s.x0..s.x1 {
                    hits[((s.y0 - 4) * 7 + x + 3) as usize] += 1;
                }
            });
        }
        assert_eq!(hits, [1; 35]);
    }
}
