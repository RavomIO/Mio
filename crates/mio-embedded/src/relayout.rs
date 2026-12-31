//! Bounded multi-pass relayout (`request_discard` equivalent) for `#![no_std]` zero-heap targets.
//!
//! When a view depends on first-frame measurement (such as a popup/dialog whose final position
//! depends on measured content size), it can call [`RelayoutPass::request_discard`] with a
//! [`DiscardReason`]. The runner discards the unstable intermediate output, suppresses
//! side effects (event consumption and animation stepping) on subsequent passes, and never
//! flushes discarded frames to a [`DisplaySink`] or [`MonoPageSink`].
//!
//! A fixed pass limit prevents infinite loops under oscillating constraints and reports a
//! structured [`RelayoutDiagnostic`] when the budget is exhausted.

use crate::damage::DamageList;
use crate::pixel::{Color, Pixel};
use crate::render::{DisplaySink, FrameStats, MonoPageSink, render_mono_pages, render_strips};
use crate::surface::{MonoPageBuffer, StripBuffer};

/// Default pass budget: first pass plus one bounded relayout pass for initial measurement.
pub const DEFAULT_MAX_RELAYOUT_PASSES: u8 = 2;

/// Reason code explaining why a layout pass requested its output to be discarded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum DiscardReason {
    /// View size was unknown before the first measurement pass.
    InitialMeasurement,
    /// Popup or overlay anchor placement changed after measuring its content.
    PopupPlacement,
    /// Text wrapping or container reflow changed the required bounds.
    ContentReflow,
    /// Layout constraint changed during the pass.
    ConstraintChange,
    /// Application-defined reason code.
    Custom(u8),
}

/// Terminal outcome of a bounded relayout cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum RelayoutStatus {
    /// Layout stabilized within the pass budget and may be committed/flushed.
    Committed,
    /// Pass budget was exhausted while the view was still requesting a discard.
    BudgetExhausted,
}

/// Diagnostic summary returned by [`run_bounded_relayout`] and the bounded render helpers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct RelayoutDiagnostic {
    /// Whether layout stabilized or hit the pass limit.
    pub status: RelayoutStatus,
    /// Total number of layout passes executed (`>= 1`).
    pub passes_run: u8,
    /// Effective pass budget (`>= 1`).
    pub max_passes: u8,
    /// Number of passes that requested discard.
    pub discarded_passes: u8,
    /// Last discard reason reported, if any.
    pub last_reason: Option<DiscardReason>,
    /// True only when `status == RelayoutStatus::Committed`.
    pub committed: bool,
}

impl RelayoutDiagnostic {
    /// Returns `true` when the pass budget was exhausted without stabilizing.
    #[inline]
    pub const fn is_exhausted(&self) -> bool {
        matches!(self.status, RelayoutStatus::BudgetExhausted)
    }
}

/// Per-pass context passed to a relayout-aware view builder.
///
/// Business event consumption and animation stepping are enabled **only** on pass `0`
/// so that re-laying out a discarded frame never double-triggers buttons or double-steps motion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RelayoutPass {
    pass: u8,
    max_passes: u8,
    consume_events: bool,
    step_animations: bool,
    discard_requested: Option<DiscardReason>,
}

impl RelayoutPass {
    /// Creates a pass context for `pass` (0-based) within `max_passes`.
    #[inline]
    const fn new(pass: u8, max_passes: u8) -> Self {
        let is_first = pass == 0;
        Self {
            pass,
            max_passes,
            consume_events: is_first,
            step_animations: is_first,
            discard_requested: None,
        }
    }

    /// Zero-based index of the current pass (`0` is the initial pass).
    #[inline]
    pub const fn pass(&self) -> u8 {
        self.pass
    }

    /// Maximum number of passes allowed for this frame.
    #[inline]
    pub const fn max_passes(&self) -> u8 {
        self.max_passes
    }

    /// Returns `true` on the initial pass (`pass == 0`).
    #[inline]
    pub const fn is_first_pass(&self) -> bool {
        self.pass == 0
    }

    /// Returns `true` when the view should consume business/input events on this pass.
    ///
    /// Always `true` on pass `0`, always `false` on relayout passes.
    #[inline]
    pub const fn can_consume_events(&self) -> bool {
        self.consume_events
    }

    /// Returns `true` when animations should advance on this pass.
    ///
    /// Always `true` on pass `0`, always `false` on relayout passes.
    #[inline]
    pub const fn can_step_animations(&self) -> bool {
        self.step_animations
    }

    /// Requests discarding the visual output of the current pass and re-running layout.
    ///
    /// Records the first reason code requested in this pass (subsequent calls on the same
    /// pass keep the earlier reason so diagnostics point to the root trigger).
    #[inline]
    pub fn request_discard(&mut self, reason: DiscardReason) {
        if self.discard_requested.is_none() {
            self.discard_requested = Some(reason);
        }
    }

    /// Returns the discard reason requested during this pass, if any.
    #[inline]
    pub const fn discard_reason(&self) -> Option<DiscardReason> {
        self.discard_requested
    }

    /// Returns `true` if a discard has been requested during this pass.
    #[inline]
    pub const fn should_discard(&self) -> bool {
        self.discard_requested.is_some()
    }
}

/// Runs `build` for at most `max_passes` (clamped to `>= 1`), discarding intermediate results
/// whenever [`RelayoutPass::request_discard`] is called.
///
/// Event consumption and animation stepping flags are enabled only on pass `0`.
pub fn run_bounded_relayout<T, F>(max_passes: u8, mut build: F) -> (T, RelayoutDiagnostic)
where
    F: FnMut(&mut RelayoutPass) -> T,
{
    let effective_max = if max_passes == 0 { 1 } else { max_passes };
    let mut discarded_passes: u8 = 0;
    let mut last_reason: Option<DiscardReason> = None;

    let mut pass: u8 = 0;
    loop {
        let mut ctx = RelayoutPass::new(pass, effective_max);
        let output = build(&mut ctx);

        if let Some(reason) = ctx.discard_reason() {
            discarded_passes = discarded_passes.saturating_add(1);
            last_reason = Some(reason);
            let next_pass = pass.saturating_add(1);
            if next_pass < effective_max {
                // Drop the unstable intermediate output and re-run layout immediately.
                drop(output);
                pass = next_pass;
                continue;
            }
            let diag = RelayoutDiagnostic {
                status: RelayoutStatus::BudgetExhausted,
                passes_run: next_pass,
                max_passes: effective_max,
                discarded_passes,
                last_reason,
                committed: false,
            };
            return (output, diag);
        }

        let diag = RelayoutDiagnostic {
            status: RelayoutStatus::Committed,
            passes_run: pass.saturating_add(1),
            max_passes: effective_max,
            discarded_passes,
            last_reason,
            committed: true,
        };
        return (output, diag);
    }
}

/// Runs bounded relayout and flushes strips to `sink` **only** if layout stabilized.
///
/// Intermediate discarded passes never reach `sink` (preventing SPI/bus writes of unstable
/// popup positions). If the pass budget is exhausted, returns `Ok((None, diag))` without
/// flushing.
pub fn render_strips_bounded<const N: usize, P, S, T, B, D>(
    max_passes: u8,
    damage: &DamageList<N>,
    clear_color: Color,
    strip_buf: &mut [P],
    sink: &mut S,
    build: B,
    mut draw: D,
) -> Result<(Option<FrameStats>, RelayoutDiagnostic), S::Error>
where
    P: Pixel,
    S: DisplaySink<P>,
    B: FnMut(&mut RelayoutPass) -> T,
    D: FnMut(&T, &mut StripBuffer<'_, P>),
{
    let (layout, diag) = run_bounded_relayout(max_passes, build);
    if !diag.committed {
        return Ok((None, diag));
    }
    let stats = render_strips(damage, clear_color, strip_buf, sink, |canvas| {
        draw(&layout, canvas);
    })?;
    Ok((Some(stats), diag))
}

/// Runs bounded relayout and flushes monochrome pages to `sink` **only** if layout stabilized.
///
/// Intermediate discarded passes never reach `sink`. If the pass budget is exhausted, returns
/// `Ok((None, diag))` without flushing.
#[allow(clippy::too_many_arguments)]
pub fn render_mono_pages_bounded<const N: usize, S, T, B, D>(
    max_passes: u8,
    damage: &DamageList<N>,
    screen_height: i32,
    clear_color: Color,
    page_buf: &mut [u8],
    sink: &mut S,
    build: B,
    mut draw: D,
) -> Result<(Option<FrameStats>, RelayoutDiagnostic), S::Error>
where
    S: MonoPageSink,
    B: FnMut(&mut RelayoutPass) -> T,
    D: FnMut(&T, &mut MonoPageBuffer<'_>),
{
    let (layout, diag) = run_bounded_relayout(max_passes, build);
    if !diag.committed {
        return Ok((None, diag));
    }
    let stats = render_mono_pages(
        damage,
        screen_height,
        clear_color,
        page_buf,
        sink,
        |canvas| {
            draw(&layout, canvas);
        },
    )?;
    Ok((Some(stats), diag))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::IRect;
    use crate::pixel::Rgb565;

    struct RecordingSink {
        flushes: u32,
        committed_x: Option<i32>,
    }

    impl DisplaySink<Rgb565> for RecordingSink {
        type Error = ();

        fn flush(&mut self, rect: IRect, _pixels: &[Rgb565]) -> Result<(), Self::Error> {
            self.flushes += 1;
            self.committed_x = Some(rect.x0);
            Ok(())
        }
    }

    struct RecordingMonoSink {
        flushes: u32,
    }

    impl MonoPageSink for RecordingMonoSink {
        type Error = ();

        fn flush_page(&mut self, _page: u8, _x0: i32, _bytes: &[u8]) -> Result<(), Self::Error> {
            self.flushes += 1;
            Ok(())
        }
    }

    #[test]
    fn popup_first_measurement_commits_only_final_position() {
        let mut measured_width: Option<i32> = None;
        let mut sink = RecordingSink {
            flushes: 0,
            committed_x: None,
        };
        let mut strip_buf = [Rgb565(0); 64];
        let mut damage = DamageList::<4>::new();
        damage.push(IRect::new(10, 0, 4, 4));

        let mut submitted_positions = [0i32; 4];
        let mut pos_count = 0usize;

        let (stats, diag) = render_strips_bounded(
            DEFAULT_MAX_RELAYOUT_PASSES,
            &damage,
            Color::BLACK,
            &mut strip_buf,
            &mut sink,
            |ctx| {
                let x = match measured_width {
                    None => {
                        // First pass measures unknown popup width and discards unstable position.
                        measured_width = Some(40);
                        ctx.request_discard(DiscardReason::PopupPlacement);
                        0
                    }
                    Some(w) => 128 - w,
                };
                if pos_count < submitted_positions.len() {
                    submitted_positions[pos_count] = x;
                    pos_count += 1;
                }
                x
            },
            |final_x, _canvas| {
                assert_eq!(*final_x, 88);
            },
        )
        .unwrap();

        assert!(stats.is_some());
        assert_eq!(sink.flushes, 1);
        assert_eq!(pos_count, 2);
        assert_eq!(submitted_positions[0], 0);
        assert_eq!(submitted_positions[1], 88);
        assert_eq!(diag.status, RelayoutStatus::Committed);
        assert_eq!(diag.passes_run, 2);
        assert_eq!(diag.discarded_passes, 1);
        assert_eq!(diag.last_reason, Some(DiscardReason::PopupPlacement));
        assert!(diag.committed);
    }

    #[test]
    fn oscillating_constraints_hit_limit_without_double_actions_or_spi_flush() {
        let mut button_actions = 0u32;
        let mut anim_steps = 0u32;
        let mut sink = RecordingSink {
            flushes: 0,
            committed_x: None,
        };
        let mut strip_buf = [Rgb565(0); 64];
        let mut damage = DamageList::<4>::new();
        damage.push(IRect::new(0, 0, 4, 4));

        let (stats, diag) = render_strips_bounded(
            DEFAULT_MAX_RELAYOUT_PASSES,
            &damage,
            Color::BLACK,
            &mut strip_buf,
            &mut sink,
            |ctx| {
                if ctx.can_consume_events() {
                    button_actions += 1;
                }
                if ctx.can_step_animations() {
                    anim_steps += 1;
                }
                // Always oscillate / request discard.
                ctx.request_discard(DiscardReason::ConstraintChange);
                ctx.pass()
            },
            |_val, _canvas| {
                panic!("draw must not run when budget is exhausted");
            },
        )
        .unwrap();

        assert!(stats.is_none());
        assert_eq!(sink.flushes, 0);
        assert_eq!(button_actions, 1);
        assert_eq!(anim_steps, 1);
        assert_eq!(diag.status, RelayoutStatus::BudgetExhausted);
        assert!(diag.is_exhausted());
        assert!(!diag.committed);
        assert_eq!(diag.passes_run, 2);
        assert_eq!(diag.max_passes, 2);
        assert_eq!(diag.discarded_passes, 2);
        assert_eq!(diag.last_reason, Some(DiscardReason::ConstraintChange));
    }

    #[test]
    fn mono_page_bounded_skips_flush_on_exhaustion() {
        let mut sink = RecordingMonoSink { flushes: 0 };
        let mut page_buf = [0u8; 32];
        let mut damage = DamageList::<4>::new();
        damage.push(IRect::new(0, 0, 8, 8));

        let (stats, diag) = render_mono_pages_bounded(
            2,
            &damage,
            64,
            Color::BLACK,
            &mut page_buf,
            &mut sink,
            |ctx| {
                ctx.request_discard(DiscardReason::InitialMeasurement);
            },
            |_, _| panic!("draw must not run when exhausted"),
        )
        .unwrap();

        assert!(stats.is_none());
        assert_eq!(sink.flushes, 0);
        assert_eq!(diag.status, RelayoutStatus::BudgetExhausted);
    }

    #[test]
    fn zero_max_passes_clamps_to_one() {
        let (_out, diag) = run_bounded_relayout(0, |ctx| {
            assert!(ctx.is_first_pass());
            assert!(ctx.can_consume_events());
            assert!(ctx.can_step_animations());
            ctx.pass()
        });

        assert_eq!(diag.max_passes, 1);
        assert_eq!(diag.passes_run, 1);
        assert_eq!(diag.status, RelayoutStatus::Committed);
    }
}
