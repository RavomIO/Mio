//! Bounded-damage focused text marquee for `#![no_std]` zero-heap UIs.
//!
//! Only scrolls when a label overflows its viewport width **and** is focused.
//! Supports configurable start/end pauses, reset on blur or text change,
//! long-frame clamping, and reduced-motion truncation.

use crate::font::{TextFont, draw_text_line};
use crate::pixel::Color;
use crate::surface::{Canvas, ClippedCanvas};
use crate::IRect;

/// Configuration for a [`MarqueeState`] controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct MarqueeConfig {
    /// Scroll speed in pixels per second. A value of `0` disables scrolling.
    pub speed_px_per_sec: u32,
    /// Pause duration at the start (offset `0`) before scrolling begins, in milliseconds.
    pub pause_start_ms: u32,
    /// Pause duration at the end (offset `overflow_px`) before resetting to `0`, in milliseconds.
    pub pause_end_ms: u32,
    /// When `true`, scrolling is disabled and the text is truncated to fit the viewport.
    pub reduced_motion: bool,
}

impl Default for MarqueeConfig {
    #[inline]
    fn default() -> Self {
        Self {
            speed_px_per_sec: 30,
            pause_start_ms: 800,
            pause_end_ms: 800,
            reduced_motion: false,
        }
    }
}

/// Current phase of a focused marquee animation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum MarqueePhase {
    /// Inactive: unfocused, fits within viewport, zero speed, or reduced motion.
    #[default]
    Idle,
    /// Holding at offset `0` before scrolling begins.
    PauseStart,
    /// Scrolling horizontally from `0` toward `overflow_px`.
    Scrolling,
    /// Holding at `overflow_px` before resetting to `0`.
    PauseEnd,
}

/// Result returned by [`MarqueeState::update`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct MarqueeUpdate {
    /// Current horizontal pixel offset to subtract from the text origin `x`.
    pub offset_px: i32,
    /// `true` when the visual output changed and the viewport rect should be redrawn.
    pub needs_redraw: bool,
    /// `true` when the marquee requires further periodic ticks (false when idle/unfocused).
    pub active: bool,
}

/// Stateful, zero-heap marquee controller with bounded dirty-region reporting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MarqueeState {
    phase: MarqueePhase,
    offset_px: i32,
    elapsed_ms: u32,
    overflow_px: i32,
    text_hash: u64,
    text_width_px: i32,
    focused: bool,
}

impl MarqueeState {
    /// Creates a new idle [`MarqueeState`].
    #[inline]
    pub const fn new() -> Self {
        Self {
            phase: MarqueePhase::Idle,
            offset_px: 0,
            elapsed_ms: 0,
            overflow_px: 0,
            text_hash: 0,
            text_width_px: 0,
            focused: false,
        }
    }

    /// Current phase.
    #[inline]
    pub const fn phase(&self) -> MarqueePhase {
        self.phase
    }

    /// Current horizontal scroll offset in pixels (`0..=overflow_px`).
    #[inline]
    pub const fn offset_px(&self) -> i32 {
        self.offset_px
    }

    /// Returns `true` while periodic ticking is needed.
    #[inline]
    pub const fn is_active(&self) -> bool {
        !matches!(self.phase, MarqueePhase::Idle)
    }

    /// Resets the marquee back to `Idle` at offset `0`.
    #[inline]
    pub fn reset(&mut self) -> bool {
        let changed = self.offset_px != 0 || self.phase != MarqueePhase::Idle;
        self.phase = MarqueePhase::Idle;
        self.offset_px = 0;
        self.elapsed_ms = 0;
        self.overflow_px = 0;
        self.focused = false;
        changed
    }

    /// Returns the bounded damage rectangle for the marquee if `needs_redraw` is `true`.
    #[inline]
    pub const fn damage_rect(&self, viewport: IRect, needs_redraw: bool) -> Option<IRect> {
        if needs_redraw && !viewport.is_empty() {
            Some(viewport)
        } else {
            None
        }
    }

    /// Advances the marquee state by `dt_ms` milliseconds.
    ///
    /// - Exact fit (`text_width_px <= viewport_width_px`): stays `Idle`, offset `0`, zero ticks.
    /// - Unfocused (`!focused`): resets to `Idle`, offset `0`, zero ticks.
    /// - Reduced motion (`config.reduced_motion`): stays `Idle`, offset `0`, zero ticks.
    /// - Mid-flight text change: resets to `PauseStart` at offset `0`.
    /// - Long frames: clamps/wraps cleanly within `0..=overflow_px` without overflow.
    pub fn update(
        &mut self,
        text: &str,
        text_width_px: i32,
        viewport_width_px: i32,
        focused: bool,
        dt_ms: u32,
        config: MarqueeConfig,
    ) -> MarqueeUpdate {
        let hash = fnv1a_64(text.as_bytes());
        let text_changed = hash != self.text_hash || text_width_px != self.text_width_px;
        let overflow = text_width_px.saturating_sub(viewport_width_px).max(0);
        let can_scroll = focused
            && overflow > 0
            && !config.reduced_motion
            && config.speed_px_per_sec > 0;

        let prev_offset = self.offset_px;
        let prev_phase = self.phase;

        self.text_hash = hash;
        self.text_width_px = text_width_px;
        self.focused = focused;

        if !can_scroll {
            self.phase = MarqueePhase::Idle;
            self.offset_px = 0;
            self.elapsed_ms = 0;
            self.overflow_px = 0;
            let needs_redraw = text_changed || prev_offset != 0 || prev_phase != MarqueePhase::Idle;
            return MarqueeUpdate {
                offset_px: 0,
                needs_redraw,
                active: false,
            };
        }

        // Entering active scrolling from idle, or text changed mid-flight.
        if prev_phase == MarqueePhase::Idle || text_changed {
            self.phase = MarqueePhase::PauseStart;
            self.offset_px = 0;
            self.elapsed_ms = 0;
            self.overflow_px = overflow;
            return MarqueeUpdate {
                offset_px: 0,
                needs_redraw: text_changed || prev_offset != 0,
                active: true,
            };
        }

        self.overflow_px = overflow;
        self.advance(dt_ms, config);

        MarqueeUpdate {
            offset_px: self.offset_px,
            needs_redraw: self.offset_px != prev_offset,
            active: true,
        }
    }

    fn advance(&mut self, dt_ms: u32, config: MarqueeConfig) {
        let overflow_u64 = self.overflow_px.max(0) as u64;
        let speed = config.speed_px_per_sec as u64;
        let scroll_ms_u64 = (overflow_u64.saturating_mul(1000)).div_ceil(speed);
        let scroll_ms = scroll_ms_u64.min(u32::MAX as u64) as u32;

        let cycle_ms = (config.pause_start_ms as u64)
            .saturating_add(scroll_ms as u64)
            .saturating_add(config.pause_end_ms as u64);
        if cycle_ms == 0 {
            self.phase = MarqueePhase::PauseStart;
            self.offset_px = 0;
            self.elapsed_ms = 0;
            return;
        }

        let mut remaining = dt_ms;
        // Bound iterations to at most one full cycle fold for arbitrarily long frames.
        if remaining as u64 >= cycle_ms {
            remaining = (remaining as u64 % cycle_ms) as u32;
        }

        for _ in 0..4 {
            match self.phase {
                MarqueePhase::PauseStart => {
                    let left = config.pause_start_ms.saturating_sub(self.elapsed_ms);
                    if remaining < left {
                        self.elapsed_ms = self.elapsed_ms.saturating_add(remaining);
                        self.offset_px = 0;
                        return;
                    }
                    remaining = remaining.saturating_sub(left);
                    self.phase = MarqueePhase::Scrolling;
                    self.elapsed_ms = 0;
                }
                MarqueePhase::Scrolling => {
                    let left = scroll_ms.saturating_sub(self.elapsed_ms);
                    if remaining < left {
                        self.elapsed_ms = self.elapsed_ms.saturating_add(remaining);
                        let px = (self.elapsed_ms as u64)
                            .saturating_mul(speed)
                            / 1000;
                        self.offset_px = px.min(overflow_u64) as i32;
                        return;
                    }
                    remaining = remaining.saturating_sub(left);
                    self.phase = MarqueePhase::PauseEnd;
                    self.elapsed_ms = 0;
                    self.offset_px = self.overflow_px;
                }
                MarqueePhase::PauseEnd => {
                    let left = config.pause_end_ms.saturating_sub(self.elapsed_ms);
                    if remaining < left {
                        self.elapsed_ms = self.elapsed_ms.saturating_add(remaining);
                        self.offset_px = self.overflow_px;
                        return;
                    }
                    remaining = remaining.saturating_sub(left);
                    self.phase = MarqueePhase::PauseStart;
                    self.elapsed_ms = 0;
                    self.offset_px = 0;
                }
                MarqueePhase::Idle => return,
            }
        }
    }
}

/// Computes the longest valid UTF-8 prefix of `text` that fits within `max_width` pixels
/// (leaving room for `ellipsis` when truncated).
pub fn truncate_prefix_for_width<'a>(
    font: &dyn TextFont,
    text: &'a str,
    max_width: i32,
    ellipsis: &str,
) -> (&'a str, bool) {
    if max_width <= 0 {
        return ("", !text.is_empty());
    }
    if font.measure_line(text).0 <= max_width {
        return (text, false);
    }
    let ellipsis_w = font.measure_line(ellipsis).0;
    if ellipsis_w >= max_width {
        return ("", true);
    }
    let budget = max_width - ellipsis_w;
    let mut last_fit = 0;
    for (idx, ch) in text.char_indices() {
        let end = idx + ch.len_utf8();
        if font.measure_line(&text[..end]).0 <= budget {
            last_fit = end;
        } else {
            break;
        }
    }
    (&text[..last_fit], true)
}

/// Draws `text` clipped strictly to `viewport`, either scrolling by `state.offset_px()` or
/// truncated with `"..."` when `reduced_motion` is enabled and the text overflows.
#[allow(clippy::too_many_arguments)]
pub fn draw_marquee<C: Canvas + ?Sized>(
    font: &dyn TextFont,
    canvas: &mut C,
    viewport: IRect,
    y: i32,
    text: &str,
    fg: Color,
    bg: Option<Color>,
    state: &MarqueeState,
    reduced_motion: bool,
) -> IRect {
    if viewport.is_empty() {
        return IRect::EMPTY;
    }
    let mut clipped = ClippedCanvas::new(canvas, viewport);
    if reduced_motion && font.measure_line(text).0 > viewport.width() {
        const ELLIPSIS: &str = "...";
        let (prefix, _) = truncate_prefix_for_width(font, text, viewport.width(), ELLIPSIS);
        let prefix_rect = draw_text_line(font, &mut clipped, viewport.x0, y, prefix, fg, bg);
        let ex = viewport.x0.saturating_add(font.measure_line(prefix).0);
        let ellipsis_rect = draw_text_line(font, &mut clipped, ex, y, ELLIPSIS, fg, bg);
        return prefix_rect.union(ellipsis_rect).intersect(viewport);
    }
    let x = viewport.x0.saturating_sub(state.offset_px());
    draw_text_line(font, &mut clipped, x, y, text, fg, bg).intersect(viewport)
}

#[inline]
const fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    let mut i = 0;
    while i < bytes.len() {
        hash ^= bytes[i] as u64;
        hash = hash.wrapping_mul(0x100000001b3);
        i += 1;
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font::FONT_5X7;
    use crate::pixel::Rgb565;
    use crate::surface::StripBuffer;

    #[test]
    fn exact_fit_does_not_start_scrolling() {
        let mut m = MarqueeState::new();
        let cfg = MarqueeConfig::default();
        let u = m.update("hello", 30, 30, true, 500, cfg);
        assert!(!u.active);
        assert_eq!(u.offset_px, 0);
        assert_eq!(m.phase(), MarqueePhase::Idle);
        // Subsequent identical tick reports zero redraw and zero periodic refresh.
        let u2 = m.update("hello", 30, 30, true, 500, cfg);
        assert!(!u2.active);
        assert!(!u2.needs_redraw);
        assert_eq!(m.damage_rect(IRect::new(0, 0, 30, 10), u2.needs_redraw), None);
    }

    #[test]
    fn focused_overflow_cycles_pause_scroll_pause_reset() {
        let mut m = MarqueeState::new();
        let cfg = MarqueeConfig {
            speed_px_per_sec: 100, // 10 ms per pixel
            pause_start_ms: 200,
            pause_end_ms: 300,
            reduced_motion: false,
        };
        // overflow = 50 - 20 = 30px -> scroll_ms = 300ms
        let u0 = m.update("0123456789", 50, 20, true, 0, cfg);
        assert!(u0.active);
        assert_eq!(m.phase(), MarqueePhase::PauseStart);
        assert_eq!(u0.offset_px, 0);

        // Still in start pause
        let u1 = m.update("0123456789", 50, 20, true, 150, cfg);
        assert_eq!(m.phase(), MarqueePhase::PauseStart);
        assert_eq!(u1.offset_px, 0);
        assert!(!u1.needs_redraw);

        // Cross into scrolling by 100ms -> 10px
        let u2 = m.update("0123456789", 50, 20, true, 150, cfg);
        assert_eq!(m.phase(), MarqueePhase::Scrolling);
        assert_eq!(u2.offset_px, 10);
        assert!(u2.needs_redraw);

        // Finish scrolling -> PauseEnd at offset 30
        let u3 = m.update("0123456789", 50, 20, true, 250, cfg);
        assert_eq!(m.phase(), MarqueePhase::PauseEnd);
        assert_eq!(u3.offset_px, 30);

        // Finish PauseEnd -> back to PauseStart at offset 0
        let u4 = m.update("0123456789", 50, 20, true, 300, cfg);
        assert_eq!(m.phase(), MarqueePhase::PauseStart);
        assert_eq!(u4.offset_px, 0);
        assert!(u4.needs_redraw);
    }

    #[test]
    fn text_change_mid_flight_resets_to_start() {
        let mut m = MarqueeState::new();
        let cfg = MarqueeConfig {
            speed_px_per_sec: 100,
            pause_start_ms: 0,
            pause_end_ms: 100,
            reduced_motion: false,
        };
        m.update("alpha-long-label", 80, 20, true, 0, cfg);
        let u1 = m.update("alpha-long-label", 80, 20, true, 200, cfg);
        assert_eq!(u1.offset_px, 20);

        let u2 = m.update("beta-new-label", 80, 20, true, 16, cfg);
        assert!(u2.active);
        assert!(u2.needs_redraw);
        assert_eq!(u2.offset_px, 0);
        assert_eq!(m.phase(), MarqueePhase::PauseStart);
    }

    #[test]
    fn blur_resets_and_stops_periodic_refresh() {
        let mut m = MarqueeState::new();
        let cfg = MarqueeConfig {
            speed_px_per_sec: 100,
            pause_start_ms: 0,
            pause_end_ms: 100,
            reduced_motion: false,
        };
        m.update("scrollable-text", 60, 20, true, 0, cfg);
        let u1 = m.update("scrollable-text", 60, 20, true, 150, cfg);
        assert!(u1.offset_px > 0);

        let u2 = m.update("scrollable-text", 60, 20, false, 16, cfg);
        assert!(!u2.active);
        assert!(u2.needs_redraw);
        assert_eq!(u2.offset_px, 0);

        // Subsequent unfocused ticks report no redraw and no active refresh.
        let u3 = m.update("scrollable-text", 60, 20, false, 500, cfg);
        assert!(!u3.active);
        assert!(!u3.needs_redraw);
        assert_eq!(u3.offset_px, 0);
    }

    #[test]
    fn long_frame_is_bounded_and_safe() {
        let mut m = MarqueeState::new();
        let cfg = MarqueeConfig {
            speed_px_per_sec: 50,
            pause_start_ms: 100,
            pause_end_ms: 100,
            reduced_motion: false,
        };
        m.update("very-long-marquee", 100, 30, true, 0, cfg);
        let u = m.update("very-long-marquee", 100, 30, true, u32::MAX / 2, cfg);
        assert!(u.active);
        assert!((0..=70).contains(&u.offset_px));
    }

    #[test]
    fn reduced_motion_disables_scrolling_and_truncates() {
        let mut m = MarqueeState::new();
        let cfg = MarqueeConfig {
            reduced_motion: true,
            ..MarqueeConfig::default()
        };
        let text = "Hello World";
        let text_w = FONT_5X7.measure_line(text).0;
        let vp_w = 30;
        let u = m.update(text, text_w, vp_w, true, 500, cfg);
        assert!(!u.active);
        assert_eq!(u.offset_px, 0);

        let (prefix, truncated) = truncate_prefix_for_width(&FONT_5X7, text, vp_w, "...");
        assert!(truncated);
        assert!(FONT_5X7.measure_line(prefix).0 + FONT_5X7.measure_line("...").0 <= vp_w);
    }

    #[test]
    fn draw_marquee_does_not_pollute_neighbor_pixels() {
        let mut pixels = [Rgb565(0); 64 * 16];
        let full = IRect::new(0, 0, 64, 16);
        let vp = IRect::new(10, 2, 24, 10);
        let fg = Color::rgb(255, 255, 255);
        let mut state = MarqueeState::new();
        let cfg = MarqueeConfig {
            speed_px_per_sec: 100,
            pause_start_ms: 0,
            pause_end_ms: 100,
            reduced_motion: false,
        };
        state.update("ABCDEFGHIJKLMNOP", 100, vp.width(), true, 0, cfg);
        state.update("ABCDEFGHIJKLMNOP", 100, vp.width(), true, 120, cfg);

        {
            let mut canvas = StripBuffer::new(full, &mut pixels).expect("valid buffer");
            draw_marquee(&FONT_5X7, &mut canvas, vp, 3, "ABCDEFGHIJKLMNOP", fg, None, &state, false);
        }

        for y in 0..16 {
            for x in 0..64 {
                if !vp.contains(x, y) {
                    assert_eq!(
                        pixels[(y * 64 + x) as usize],
                        Rgb565(0),
                        "neighbor pixel ({x}, {y}) was modified outside viewport"
                    );
                }
            }
        }
    }
}
