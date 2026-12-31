//! Paint-only animated canvas registry (`#![no_std]`, zero-heap).
//!
//! When only registered, visible animated regions request redraws and neither
//! layout nor occlusion state has changed (and no input is held), the engine
//! reuses the cached layout and replays only the animated regions along with
//! their optional underlay/foreground layers, avoiding static UI rebuilds.

use crate::damage::DamageList;
use crate::surface::Canvas;
use crate::ui::Theme;
use crate::IRect;

/// Caller-owned draw function for a registered animated canvas region.
///
/// Using a plain function pointer avoids borrowing temporary closures across frames.
pub type CanvasPaintFn<C> = fn(&mut C, IRect, Theme);

/// Outcome of a frame update decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameAction {
    /// Nothing changed; skip both layout and paint.
    Idle,
    /// Only independent animated regions changed; reused cached layout.
    PaintOnly {
        /// Number of animated regions replayed in this frame.
        regions: usize,
    },
    /// Full UI layout build and paint was executed.
    FullLayout,
}

/// Statistics for verifying that paint-only frames avoid static UI rebuilds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AnimFrameStats {
    /// Number of times the static UI layout builder was invoked.
    pub layout_builds: u32,
    /// Number of frames serviced via the paint-only fast path.
    pub paint_only_frames: u32,
    /// Number of idle frames skipped entirely.
    pub idle_frames: u32,
}

/// A single registered animated canvas entry.
#[derive(Clone, Copy)]
pub struct AnimatedCanvasEntry<C: Canvas> {
    /// Stable identifier for this animated region.
    pub id: u32,
    /// Cached layout rectangle from the last full layout build.
    pub rect: IRect,
    /// Cached theme from the last full layout build.
    pub theme: Theme,
    /// Caller-owned paint function for the animated region itself.
    pub paint: CanvasPaintFn<C>,
    /// Optional foreground overlay replayed after the animated region to preserve occlusion.
    pub foreground: Option<CanvasPaintFn<C>>,
    /// When `false`, the region is hidden and will not request redraws.
    pub visible: bool,
    /// Whether this region requested a redraw for the next frame.
    pub dirty: bool,
    /// Whether a foreground occlusion currently overlaps this region.
    pub occluded: bool,
}

/// Fixed-capacity, zero-heap registry for independent animated canvas regions.
pub struct AnimatedCanvasRegistry<C: Canvas, const N: usize = 8> {
    entries: [Option<AnimatedCanvasEntry<C>>; N],
    len: usize,
    layout_valid: bool,
    layout_invalidated: bool,
    occlusion_changed: bool,
    stats: AnimFrameStats,
}

impl<C: Canvas, const N: usize> Default for AnimatedCanvasRegistry<C, N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<C: Canvas, const N: usize> AnimatedCanvasRegistry<C, N> {
    /// Creates an empty fixed-capacity registry.
    pub const fn new() -> Self {
        Self {
            entries: [const { None }; N],
            len: 0,
            layout_valid: false,
            layout_invalidated: true,
            occlusion_changed: false,
            stats: AnimFrameStats {
                layout_builds: 0,
                paint_only_frames: 0,
                idle_frames: 0,
            },
        }
    }

    /// Registers or updates an animated canvas region by `id`.
    ///
    /// Returns `true` if the entry was stored, or `false` if the registry is full.
    pub fn register(
        &mut self,
        id: u32,
        rect: IRect,
        theme: Theme,
        paint: CanvasPaintFn<C>,
        foreground: Option<CanvasPaintFn<C>>,
        visible: bool,
    ) -> bool {
        if let Some(existing) = self.find_mut(id) {
            existing.rect = rect;
            existing.theme = theme;
            existing.paint = paint;
            existing.foreground = foreground;
            existing.visible = visible;
            return true;
        }
        for slot in self.entries.iter_mut() {
            if slot.is_none() {
                *slot = Some(AnimatedCanvasEntry {
                    id,
                    rect,
                    theme,
                    paint,
                    foreground,
                    visible,
                    dirty: false,
                    occluded: false,
                });
                self.len += 1;
                return true;
            }
        }
        false
    }

    /// Requests a redraw for the animated region `id` if it exists and is visible.
    ///
    /// Returns `true` when the request was accepted.
    pub fn request_redraw(&mut self, id: u32) -> bool {
        if let Some(entry) = self.find_mut(id)
            && entry.visible
        {
            entry.dirty = true;
            return true;
        }
        false
    }

    /// Shows or hides a registered animated region. Hidden regions clear their dirty flag.
    pub fn set_visible(&mut self, id: u32, visible: bool) -> bool {
        if let Some(entry) = self.find_mut(id) {
            entry.visible = visible;
            if !visible {
                entry.dirty = false;
            }
            return true;
        }
        false
    }

    /// Updates the occlusion state of a registered region.
    ///
    /// If the state changes, the next frame falls back to a full layout pass.
    pub fn set_occluded(&mut self, id: u32, occluded: bool) -> bool {
        if let Some(entry) = self.find_mut(id) {
            if entry.occluded != occluded {
                entry.occluded = occluded;
                self.occlusion_changed = true;
            }
            return true;
        }
        false
    }

    /// Explicitly marks the cached layout as invalid so the next frame rebuilds it.
    pub fn invalidate_layout(&mut self) {
        self.layout_invalidated = true;
    }

    /// Returns the number of registered entries.
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` if no entries are registered.
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns cumulative frame scheduling statistics.
    pub const fn stats(&self) -> AnimFrameStats {
        self.stats
    }

    /// Returns `true` if any visible registered region currently requests a redraw.
    pub fn has_dirty_animation(&self) -> bool {
        self.entries
            .iter()
            .flatten()
            .any(|e| e.visible && e.dirty)
    }

    /// Runs one frame using either the paint-only fast path or a full layout build.
    ///
    /// Falls back to `full_layout` when:
    /// - no valid cached layout exists yet,
    /// - `invalidate_layout()` was called,
    /// - occlusion state changed since the last full layout, or
    /// - `input_held` is `true` (e.g. a key/pointer is held down).
    ///
    /// When taking the paint-only path, each dirty visible region is replayed with
    /// its optional `underlay` (before) and registered `foreground` (after), and its
    /// bounds are added to `damage`.
    pub fn step_frame<const D: usize>(
        &mut self,
        canvas: &mut C,
        damage: &mut DamageList<D>,
        input_held: bool,
        underlay: Option<CanvasPaintFn<C>>,
        mut full_layout: impl FnMut(&mut Self, &mut C, &mut DamageList<D>),
    ) -> FrameAction {
        let needs_full = !self.layout_valid
            || self.layout_invalidated
            || self.occlusion_changed
            || input_held;

        if needs_full {
            full_layout(self, canvas, damage);
            self.layout_valid = true;
            self.layout_invalidated = false;
            self.occlusion_changed = false;
            for entry in self.entries.iter_mut().flatten() {
                entry.dirty = false;
            }
            self.stats.layout_builds += 1;
            return FrameAction::FullLayout;
        }

        if !self.has_dirty_animation() {
            self.stats.idle_frames += 1;
            return FrameAction::Idle;
        }

        let mut regions = 0usize;
        for entry in self.entries.iter_mut().flatten() {
            if !entry.visible || !entry.dirty {
                continue;
            }
            entry.dirty = false;
            if entry.rect.is_empty() {
                continue;
            }
            damage.push(entry.rect);
            if let Some(bg) = underlay {
                bg(canvas, entry.rect, entry.theme);
            }
            (entry.paint)(canvas, entry.rect, entry.theme);
            if let Some(fg) = entry.foreground {
                fg(canvas, entry.rect, entry.theme);
            }
            regions += 1;
        }

        self.stats.paint_only_frames += 1;
        FrameAction::PaintOnly { regions }
    }

    fn find_mut(&mut self, id: u32) -> Option<&mut AnimatedCanvasEntry<C>> {
        self.entries
            .iter_mut()
            .flatten()
            .find(|e| e.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pixel::{Color, Rgb565};
    use crate::surface::StripBuffer;
    use core::sync::atomic::{AtomicI32, Ordering};

    const W: usize = 64;
    const H: usize = 32;
    const FULL: IRect = IRect::new(0, 0, W as i32, H as i32);

    static GAUGE_PHASE_120: AtomicI32 = AtomicI32::new(0);
    static GAUGE_PHASE_OCCLUSION: AtomicI32 = AtomicI32::new(0);

    fn paint_underlay(canvas: &mut StripBuffer<'_, Rgb565>, rect: IRect, _theme: Theme) {
        canvas.fill_rect(rect, Color::rgb(16, 20, 28));
    }

    fn paint_gauge_with(
        canvas: &mut StripBuffer<'_, Rgb565>,
        rect: IRect,
        phase: i32,
    ) {
        let fill_w = (phase.rem_euclid(rect.width())).max(1);
        canvas.fill_rect(
            IRect::new(rect.x0, rect.y0, fill_w, rect.height()),
            Color::rgb(240, 180, 40),
        );
    }

    fn paint_gauge_120(canvas: &mut StripBuffer<'_, Rgb565>, rect: IRect, _theme: Theme) {
        paint_gauge_with(canvas, rect, GAUGE_PHASE_120.load(Ordering::Relaxed));
    }

    fn paint_gauge_occ(canvas: &mut StripBuffer<'_, Rgb565>, rect: IRect, _theme: Theme) {
        paint_gauge_with(canvas, rect, GAUGE_PHASE_OCCLUSION.load(Ordering::Relaxed));
    }

    fn paint_foreground_badge(
        canvas: &mut StripBuffer<'_, Rgb565>,
        rect: IRect,
        _theme: Theme,
    ) {
        // Occluding badge in the bottom-right corner of the animated region.
        let badge = IRect::new(rect.x1 - 8, rect.y1 - 8, 8, 8);
        canvas.fill_rect(badge, Color::rgb(220, 40, 60));
    }

    #[test]
    fn gauge_120_frames_reuses_layout_and_stops_when_hidden() {
        let mut reg: AnimatedCanvasRegistry<StripBuffer<'_, Rgb565>, 4> =
            AnimatedCanvasRegistry::new();
        let mut raw = [Rgb565(0); W * H];
        let mut canvas = StripBuffer::new(FULL, &mut raw).expect("valid strip");
        let mut damage = DamageList::<8>::new();
        let theme = Theme::default();
        let gauge_rect = IRect::new(8, 6, 40, 20);

        let action =
            reg.step_frame(&mut canvas, &mut damage, false, Some(paint_underlay), |r, c, _d| {
                c.fill_rect(FULL, Color::rgb(0, 0, 0));
                assert!(r.register(
                    1,
                    gauge_rect,
                    theme,
                    paint_gauge_120,
                    Some(paint_foreground_badge),
                    true,
                ));
                paint_underlay(c, gauge_rect, theme);
                paint_gauge_120(c, gauge_rect, theme);
                paint_foreground_badge(c, gauge_rect, theme);
            });
        assert_eq!(action, FrameAction::FullLayout);
        assert_eq!(reg.stats().layout_builds, 1);

        for frame in 1..=120 {
            GAUGE_PHASE_120.store(frame, Ordering::Relaxed);
            damage.clear();
            assert!(reg.request_redraw(1));
            let act = reg.step_frame(
                &mut canvas,
                &mut damage,
                false,
                Some(paint_underlay),
                |_, _, _| panic!("static UI layout must not rebuild during paint-only animation"),
            );
            assert_eq!(act, FrameAction::PaintOnly { regions: 1 });
            assert!(!damage.is_empty());
        }

        let stats = reg.stats();
        assert_eq!(stats.layout_builds, 1);
        assert_eq!(stats.paint_only_frames, 120);
        assert_eq!(stats.idle_frames, 0);

        // Hide the animated region: redraw requests stop immediately.
        assert!(reg.set_visible(1, false));
        assert!(!reg.request_redraw(1));
        damage.clear();
        let idle = reg.step_frame(
            &mut canvas,
            &mut damage,
            false,
            Some(paint_underlay),
            |_, _, _| panic!("hidden animation must not trigger layout"),
        );
        assert_eq!(idle, FrameAction::Idle);
        assert!(damage.is_empty());
        assert_eq!(reg.stats().idle_frames, 1);
    }

    #[test]
    fn paint_only_matches_full_redraw_with_foreground_occlusion() {
        let mut reg: AnimatedCanvasRegistry<StripBuffer<'_, Rgb565>, 4> =
            AnimatedCanvasRegistry::new();
        let mut raw_fast = [Rgb565(0); W * H];
        let mut raw_full = [Rgb565(0); W * H];
        let mut fast = StripBuffer::new(FULL, &mut raw_fast).expect("valid strip");
        let mut ref_full = StripBuffer::new(FULL, &mut raw_full).expect("valid strip");
        let mut damage = DamageList::<8>::new();
        let theme = Theme::default();
        let gauge_rect = IRect::new(10, 6, 36, 18);

        let full_draw = |c: &mut StripBuffer<'_, Rgb565>| {
            c.fill_rect(FULL, Color::rgb(4, 8, 12));
            paint_underlay(c, gauge_rect, theme);
            paint_gauge_occ(c, gauge_rect, theme);
            paint_foreground_badge(c, gauge_rect, theme);
        };

        GAUGE_PHASE_OCCLUSION.store(3, Ordering::Relaxed);
        reg.step_frame(&mut fast, &mut damage, false, Some(paint_underlay), |r, c, _d| {
            r.register(
                7,
                gauge_rect,
                theme,
                paint_gauge_occ,
                Some(paint_foreground_badge),
                true,
            );
            full_draw(c);
        });
        full_draw(&mut ref_full);
        assert_eq!(fast.pixels(), ref_full.pixels());

        for phase in [5, 12, 24, 35, 1] {
            GAUGE_PHASE_OCCLUSION.store(phase, Ordering::Relaxed);
            damage.clear();
            assert!(reg.request_redraw(7));
            let act = reg.step_frame(
                &mut fast,
                &mut damage,
                false,
                Some(paint_underlay),
                |_, _, _| panic!("unexpected full layout"),
            );
            assert_eq!(act, FrameAction::PaintOnly { regions: 1 });

            ref_full.fill_rect(FULL, Color::rgb(0, 0, 0));
            full_draw(&mut ref_full);
            assert_eq!(fast.pixels(), ref_full.pixels());
        }
    }

    #[test]
    fn fallbacks_trigger_full_layout() {
        let mut reg: AnimatedCanvasRegistry<StripBuffer<'_, Rgb565>, 4> =
            AnimatedCanvasRegistry::new();
        let mut raw = [Rgb565(0); W * H];
        let mut canvas = StripBuffer::new(FULL, &mut raw).expect("valid strip");
        let mut damage = DamageList::<8>::new();
        let theme = Theme::default();
        let gauge_rect = IRect::new(4, 4, 24, 16);

        let build = |r: &mut AnimatedCanvasRegistry<StripBuffer<'_, Rgb565>, 4>,
                     _c: &mut StripBuffer<'_, Rgb565>,
                     _d: &mut DamageList<8>| {
            r.register(1, gauge_rect, theme, paint_gauge_120, None, true);
        };

        assert_eq!(
            reg.step_frame(&mut canvas, &mut damage, false, None, build),
            FrameAction::FullLayout
        );
        assert_eq!(reg.stats().layout_builds, 1);

        // Input held forces full layout.
        reg.request_redraw(1);
        assert_eq!(
            reg.step_frame(&mut canvas, &mut damage, true, None, build),
            FrameAction::FullLayout
        );
        assert_eq!(reg.stats().layout_builds, 2);

        // Layout invalidation forces full layout.
        reg.invalidate_layout();
        assert_eq!(
            reg.step_frame(&mut canvas, &mut damage, false, None, build),
            FrameAction::FullLayout
        );
        assert_eq!(reg.stats().layout_builds, 3);

        // Occlusion state change forces full layout.
        reg.set_occluded(1, true);
        assert_eq!(
            reg.step_frame(&mut canvas, &mut damage, false, None, build),
            FrameAction::FullLayout
        );
        assert_eq!(reg.stats().layout_builds, 4);
    }
}
