//! Platform Abstraction Layer (`Pal`) traits and single-threaded input state machine.
//!
//! Core UI and rendering logic depends only on [`Pal`], [`Clock`], [`InputSource`], and
//! [`DisplaySink`](crate::DisplaySink) / [`MonoPageSink`](crate::MonoPageSink), keeping
//! application and widget code completely free of platform `#[cfg]` attributes.

use core::fmt;

use crate::IRect;
use crate::ui::Input;

/// Monotonic millisecond clock (`u32` wraps every ~49.7 days; use [`elapsed_ms`] for deltas).
pub trait Clock {
    /// Current monotonic timestamp in milliseconds.
    fn now_ms(&self) -> u32;
}

/// Computes wrap-safe elapsed milliseconds between `now` and an earlier timestamp `since`.
#[inline]
pub const fn elapsed_ms(now: u32, since: u32) -> u32 {
    now.wrapping_sub(since)
}

/// Decoupled voice intent recognized by an on-device ASR/keyword-spotting source.
///
/// Independent of any specific microphone, codec, or NPU SDK.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum VoiceIntent {
    /// Wake-word detected (e.g. assistant activation).
    Wake,
    /// Voice confirmation ("yes", "confirm", "ok").
    Confirm,
    /// Voice cancellation / back / dismiss ("no", "cancel").
    Cancel,
    /// Move focus to the next interactive widget by voice.
    NavigateNext,
    /// Move focus to the previous interactive widget by voice.
    NavigatePrev,
    /// Relative value adjustment by voice (e.g. volume/brightness delta).
    Adjust(i32),
    /// Application-defined semantic command ID.
    Command(u16),
}

/// Cardinal direction for sensor-agnostic swipe or tilt gestures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum GestureDirection {
    Up,
    Down,
    Left,
    Right,
}

/// Sensor-agnostic gesture event (touch, radar, ToF, IMU, or vision NPU).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum GestureKind {
    Tap,
    DoubleTap,
    LongPress,
    Swipe(GestureDirection),
    Shake,
    Tilt(GestureDirection),
    /// Application-defined gesture ID.
    Custom(u16),
}

/// Lifecycle state of an on-device AI agent observable by the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum AgentState {
    #[default]
    Idle,
    Listening,
    Thinking,
    Speaking,
}

/// Semantic context or suggestion emitted by an on-device agent runtime.
///
/// Decoupled from any specific inference engine or transport.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum AgentContext {
    /// Agent transitioned to a new interaction state.
    StateChanged(AgentState),
    /// Agent directs UI focus to a specific focusable widget index.
    FocusTarget(usize),
    /// Agent suggests an application-defined action ID for user confirmation.
    SuggestAction(u16),
    /// Agent signals a scene/context tag change (e.g. workout, sleep, alert).
    ContextTag(u16),
}

/// Hardware or host input event polled in a single-threaded main loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum PalEvent {
    /// Pointer / touch moved to physical pixel `(x, y)`.
    PointerMove { x: i32, y: i32 },
    /// Pointer / touch pressed at physical pixel `(x, y)`.
    PointerDown { x: i32, y: i32 },
    /// Pointer / touch released at physical pixel `(x, y)`.
    PointerUp { x: i32, y: i32 },
    /// Move focus to the next interactive widget (Tab / Down / Encoder CW).
    FocusNext,
    /// Move focus to the previous interactive widget (Shift+Tab / Up / Encoder CCW).
    FocusPrev,
    /// Incremental value adjustment (Left/Right arrow or rotary encoder step).
    Adjust(i32),
    /// Activate focused widget (Enter / Space / GPIO confirm button).
    Confirm,
    /// Host window expose/resize or panel wake requiring a full screen refresh.
    RedrawRequested,
    /// Host requested clean shutdown (window close / Escape).
    Quit,
    /// Decoupled voice intent with confidence percentage (`0..=100`).
    VoiceIntent { intent: VoiceIntent, confidence: u8 },
    /// Sensor-agnostic gesture event.
    Gesture(GestureKind),
    /// On-device agent semantic context or state update.
    AgentContext(AgentContext),
}

/// Non-blocking event source polled once per frame in a single-threaded loop.
pub trait InputSource {
    type Error;

    /// Pops the next queued input event, or `Ok(None)` when no more events are pending.
    fn poll_event(&mut self) -> Result<Option<PalEvent>, Self::Error>;
}

/// Unified Platform Abstraction Layer binding display sink, non-blocking input, and timer.
pub trait Pal {
    /// Concrete display sink (`DisplaySink<P>` or `MonoPageSink`).
    type Display;
    /// Platform input polling error type.
    type InputError;

    /// Physical pixel bounds of the display (`0..width × 0..height`).
    fn screen_bounds(&self) -> IRect;

    /// Mutable access to the underlying display sink for `render_strips` / `render_mono_pages`.
    fn display(&mut self) -> &mut Self::Display;

    /// Monotonic millisecond timestamp (SysTick on MCU, `Instant` on OS/Linux).
    fn now_ms(&self) -> u32;

    /// Polls the next pending hardware or window event without blocking.
    fn poll_event(&mut self) -> Result<Option<PalEvent>, Self::InputError>;
}

/// Custom `#![no_std]` error enum unifying display and input failures without requiring `std`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum PalError<D, I> {
    Display(D),
    Input(I),
}

impl<D: fmt::Display, I: fmt::Display> fmt::Display for PalError<D, I> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Display(e) => write!(f, "display error: {e}"),
            Self::Input(e) => write!(f, "input error: {e}"),
        }
    }
}

#[cfg(feature = "std")]
impl<D, I> std::error::Error for PalError<D, I>
where
    D: fmt::Debug + fmt::Display,
    I: fmt::Debug + fmt::Display,
{
}

/// Per-frame aggregated input snapshot produced by [`InputTracker::poll_frame`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct FrameInput {
    /// Immediate-mode widget input snapshot for [`Ui::new`](crate::Ui::new).
    pub ui: Input,
    /// Currently focused widget index.
    pub focus_index: usize,
    /// Accumulated `PalEvent::Adjust` / `VoiceIntent::Adjust` delta during this frame.
    pub adjust_delta: i32,
    /// True if any pointer, focus, confirm, adjust, or semantic state changed this frame.
    pub interacted: bool,
    /// True if the host requested a full screen redraw (expose/wake).
    pub redraw_requested: bool,
    /// True if the host requested application exit.
    pub quit_requested: bool,
    /// Latest voice intent received during this frame, if any.
    pub voice_intent: Option<VoiceIntent>,
    /// Confidence (`0..=100`) associated with `voice_intent`, or `0` when none.
    pub voice_confidence: u8,
    /// Latest sensor-agnostic gesture received during this frame, if any.
    pub gesture: Option<GestureKind>,
    /// Latest on-device agent context event received during this frame, if any.
    pub agent_context: Option<AgentContext>,
    /// Current persistent on-device agent lifecycle state tracked across frames.
    pub agent_state: AgentState,
}

/// Zero-allocation stateful tracker converting discrete [`PalEvent`]s into per-frame [`FrameInput`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InputTracker {
    pointer: Option<(i32, i32)>,
    pointer_down: bool,
    focus_index: usize,
    focusable_count: usize,
    agent_state: AgentState,
}

impl InputTracker {
    /// Creates a new tracker with focus on widget `0`.
    pub const fn new() -> Self {
        Self {
            pointer: None,
            pointer_down: false,
            focus_index: 0,
            focusable_count: 0,
            agent_state: AgentState::Idle,
        }
    }

    /// Current focused widget index.
    #[inline]
    pub const fn focus_index(&self) -> usize {
        self.focus_index
    }

    /// Current persistent on-device agent lifecycle state.
    #[inline]
    pub const fn agent_state(&self) -> AgentState {
        self.agent_state
    }

    /// Updates the known number of focusable widgets from the last rendered [`Ui::focusable_count`](crate::Ui::focusable_count),
    /// clamping/wrapping `focus_index` when needed.
    #[inline]
    pub fn sync_focusable_count(&mut self, count: usize) {
        self.focusable_count = count;
        if count > 0 && self.focus_index >= count {
            self.focus_index %= count;
        }
    }

    #[inline]
    fn step_focus_next(&mut self) {
        if self.focusable_count > 0 {
            self.focus_index = (self.focus_index + 1) % self.focusable_count;
        } else {
            self.focus_index = self.focus_index.saturating_add(1);
        }
    }

    #[inline]
    fn step_focus_prev(&mut self) {
        if self.focusable_count > 0 {
            self.focus_index =
                (self.focus_index + self.focusable_count - 1) % self.focusable_count;
        } else {
            self.focus_index = self.focus_index.saturating_sub(1);
        }
    }

    /// Drains all pending [`PalEvent`]s from `pal` and returns the aggregated [`FrameInput`].
    pub fn poll_frame<P: Pal>(&mut self, pal: &mut P) -> Result<FrameInput, P::InputError> {
        let mut out = FrameInput {
            ui: Input {
                pointer: self.pointer,
                pointer_down: self.pointer_down,
                pointer_clicked: false,
                confirm: false,
            },
            focus_index: self.focus_index,
            adjust_delta: 0,
            interacted: false,
            redraw_requested: false,
            quit_requested: false,
            voice_intent: None,
            voice_confidence: 0,
            gesture: None,
            agent_context: None,
            agent_state: self.agent_state,
        };

        while let Some(ev) = pal.poll_event()? {
            self.apply_event(ev, &mut out);
        }

        out.ui.pointer = self.pointer;
        out.ui.pointer_down = self.pointer_down;
        out.focus_index = self.focus_index;
        out.agent_state = self.agent_state;
        Ok(out)
    }

    /// Applies a single [`PalEvent`] into `out` (useful when feeding events manually in tests or ISRs).
    pub fn apply_event(&mut self, ev: PalEvent, out: &mut FrameInput) {
        match ev {
            PalEvent::PointerMove { x, y } => {
                if self.pointer != Some((x, y)) {
                    self.pointer = Some((x, y));
                    out.interacted = true;
                }
            }
            PalEvent::PointerDown { x, y } => {
                self.pointer = Some((x, y));
                if !self.pointer_down {
                    self.pointer_down = true;
                    out.interacted = true;
                }
            }
            PalEvent::PointerUp { x, y } => {
                self.pointer = Some((x, y));
                if self.pointer_down {
                    self.pointer_down = false;
                    out.ui.pointer_clicked = true;
                }
                out.interacted = true;
            }
            PalEvent::FocusNext => {
                self.step_focus_next();
                out.interacted = true;
            }
            PalEvent::FocusPrev => {
                self.step_focus_prev();
                out.interacted = true;
            }
            PalEvent::Adjust(delta) => {
                if delta != 0 {
                    out.adjust_delta = out.adjust_delta.saturating_add(delta);
                    out.interacted = true;
                }
            }
            PalEvent::Confirm => {
                out.ui.confirm = true;
                out.interacted = true;
            }
            PalEvent::RedrawRequested => {
                out.redraw_requested = true;
            }
            PalEvent::Quit => {
                out.quit_requested = true;
            }
            PalEvent::VoiceIntent { intent, confidence } => {
                out.voice_intent = Some(intent);
                out.voice_confidence = confidence.min(100);
                out.interacted = true;
                match intent {
                    VoiceIntent::Confirm => out.ui.confirm = true,
                    VoiceIntent::NavigateNext => self.step_focus_next(),
                    VoiceIntent::NavigatePrev => self.step_focus_prev(),
                    VoiceIntent::Adjust(delta) => {
                        if delta != 0 {
                            out.adjust_delta = out.adjust_delta.saturating_add(delta);
                        }
                    }
                    VoiceIntent::Wake | VoiceIntent::Cancel | VoiceIntent::Command(_) => {}
                }
            }
            PalEvent::Gesture(kind) => {
                out.gesture = Some(kind);
                out.interacted = true;
            }
            PalEvent::AgentContext(ctx) => {
                out.agent_context = Some(ctx);
                out.interacted = true;
                match ctx {
                    AgentContext::StateChanged(state) => {
                        self.agent_state = state;
                    }
                    AgentContext::FocusTarget(idx) => {
                        self.focus_index = if self.focusable_count > 0 {
                            idx % self.focusable_count
                        } else {
                            idx
                        };
                    }
                    AgentContext::SuggestAction(_) | AgentContext::ContextTag(_) => {}
                }
            }
        }
        out.ui.pointer = self.pointer;
        out.ui.pointer_down = self.pointer_down;
        out.focus_index = self.focus_index;
        out.agent_state = self.agent_state;
    }
}

/// Generic `#![no_std]` composite PAL assembling any display sink, [`InputSource`], and [`Clock`].
///
/// Ideal for bare-metal targets (`STM32`, `ESP32-C3`, `CH32`) where display, GPIO input, and
/// `SysTick` / `mtime` clock come from separate board peripherals.
pub struct EmbeddedPal<D, I, C> {
    bounds: IRect,
    display: D,
    input: I,
    clock: C,
}

impl<D, I, C> EmbeddedPal<D, I, C> {
    /// Wraps `display`, `input`, and `clock` into a unified [`Pal`] covering `bounds`.
    pub const fn new(bounds: IRect, display: D, input: I, clock: C) -> Self {
        Self {
            bounds,
            display,
            input,
            clock,
        }
    }

    /// Borrows the underlying display, input source, and clock.
    #[inline]
    pub const fn parts(&self) -> (&D, &I, &C) {
        (&self.display, &self.input, &self.clock)
    }

    /// Mutably borrows the underlying display, input source, and clock.
    #[inline]
    pub fn parts_mut(&mut self) -> (&mut D, &mut I, &mut C) {
        (&mut self.display, &mut self.input, &mut self.clock)
    }

    /// Consumes the PAL and returns `(display, input, clock)`.
    #[inline]
    pub fn into_parts(self) -> (D, I, C) {
        (self.display, self.input, self.clock)
    }
}

impl<D, I, C> Pal for EmbeddedPal<D, I, C>
where
    I: InputSource,
    C: Clock,
{
    type Display = D;
    type InputError = I::Error;

    #[inline]
    fn screen_bounds(&self) -> IRect {
        self.bounds
    }

    #[inline]
    fn display(&mut self) -> &mut Self::Display {
        &mut self.display
    }

    #[inline]
    fn now_ms(&self) -> u32 {
        self.clock.now_ms()
    }

    #[inline]
    fn poll_event(&mut self) -> Result<Option<PalEvent>, Self::InputError> {
        self.input.poll_event()
    }
}

/// Lock-free `AtomicU32` millisecond clock driven by a bare-metal `SysTick` or timer ISR.
#[cfg(target_has_atomic = "32")]
pub struct AtomicClock {
    ms: core::sync::atomic::AtomicU32,
}

#[cfg(target_has_atomic = "32")]
impl Default for AtomicClock {
    fn default() -> Self {
        Self::new(0)
    }
}

#[cfg(target_has_atomic = "32")]
impl AtomicClock {
    /// Creates an atomic millisecond counter initialized to `initial_ms`.
    pub const fn new(initial_ms: u32) -> Self {
        Self {
            ms: core::sync::atomic::AtomicU32::new(initial_ms),
        }
    }

    /// Advances the clock by `delta_ms` (safe to call from a timer/SysTick interrupt handler).
    #[inline]
    pub fn tick(&self, delta_ms: u32) {
        self.ms
            .fetch_add(delta_ms, core::sync::atomic::Ordering::Relaxed);
    }

    /// Sets the current millisecond timestamp directly.
    #[inline]
    pub fn set(&self, now_ms: u32) {
        self.ms.store(now_ms, core::sync::atomic::Ordering::Relaxed);
    }
}

#[cfg(target_has_atomic = "32")]
impl Clock for AtomicClock {
    #[inline]
    fn now_ms(&self) -> u32 {
        self.ms.load(core::sync::atomic::Ordering::Relaxed)
    }
}

impl<C: Clock + ?Sized> Clock for &C {
    #[inline]
    fn now_ms(&self) -> u32 {
        (**self).now_ms()
    }
}

/// No-op input source for display-only firmware or headless benchmarks.
#[derive(Debug, Clone, Copy, Default)]
pub struct NullInput;

impl InputSource for NullInput {
    type Error = core::convert::Infallible;

    #[inline]
    fn poll_event(&mut self) -> Result<Option<PalEvent>, Self::Error> {
        Ok(None)
    }
}

/// Zero-allocation [`InputSource`] multiplexer combining two decoupled input sources
/// (e.g. physical GPIO keypad + voice/NPU semantic event source).
///
/// Polls `primary` first; when empty, polls `secondary`.
#[derive(Debug, Clone, Copy, Default)]
pub struct MergedInput<A, B> {
    primary: A,
    secondary: B,
}

impl<A, B> MergedInput<A, B> {
    /// Creates a composite input source polling `primary` before `secondary`.
    pub const fn new(primary: A, secondary: B) -> Self {
        Self { primary, secondary }
    }

    /// Borrows `(primary, secondary)`.
    #[inline]
    pub const fn parts(&self) -> (&A, &B) {
        (&self.primary, &self.secondary)
    }

    /// Mutably borrows `(primary, secondary)`.
    #[inline]
    pub fn parts_mut(&mut self) -> (&mut A, &mut B) {
        (&mut self.primary, &mut self.secondary)
    }

    /// Consumes the multiplexer and returns `(primary, secondary)`.
    #[inline]
    pub fn into_parts(self) -> (A, B) {
        (self.primary, self.secondary)
    }
}

impl<A, B> InputSource for MergedInput<A, B>
where
    A: InputSource,
    B: InputSource<Error = A::Error>,
{
    type Error = A::Error;

    #[inline]
    fn poll_event(&mut self) -> Result<Option<PalEvent>, Self::Error> {
        if let Some(ev) = self.primary.poll_event()? {
            return Ok(Some(ev));
        }
        self.secondary.poll_event()
    }
}

/// Configuration for time-based button / encoder auto-repeat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct RepeatConfig {
    /// Delay in milliseconds from initial press before the first repeat fires.
    pub initial_delay_ms: u32,
    /// Interval in milliseconds between consecutive repeats. `0` disables auto-repeat.
    pub interval_ms: u32,
    /// Maximum step magnitude per repeat tick (effective minimum is `1`).
    pub max_accel_step: i32,
    /// Number of repeats after which step magnitude increases by `1`.
    /// `0` disables acceleration (step magnitude stays `1`).
    pub accel_after_steps: u16,
    /// Maximum number of repeat ticks emitted in a single [`KeyRepeater::update`] call.
    pub max_catchup_steps: u16,
}

impl RepeatConfig {
    /// Default configuration suitable for embedded buttons and rotary encoders.
    pub const DEFAULT: Self = Self {
        initial_delay_ms: 400,
        interval_ms: 100,
        max_accel_step: 4,
        accel_after_steps: 5,
        max_catchup_steps: 4,
    };

    /// Returns a configuration with auto-repeat disabled (only initial presses fire).
    pub const fn disabled() -> Self {
        Self {
            initial_delay_ms: 0,
            interval_ms: 0,
            max_accel_step: 1,
            accel_after_steps: 0,
            max_catchup_steps: 0,
        }
    }
}

impl Default for RepeatConfig {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Zero-allocation, frame-rate-independent auto-repeat state machine for keys and encoders.
///
/// Tracks hold duration with wrap-safe [`elapsed_ms`] arithmetic on caller-supplied `u32`
/// monotonic timestamps, supports capped acceleration, and bounds catch-up bursts after
/// late polls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyRepeater {
    config: RepeatConfig,
    active_dir: i32,
    last_tick_ms: u32,
    in_initial_delay: bool,
    repeat_count: u32,
}

impl Default for KeyRepeater {
    fn default() -> Self {
        Self::new(RepeatConfig::DEFAULT)
    }
}

impl KeyRepeater {
    /// Creates an idle repeater with the given timing and acceleration config.
    pub const fn new(config: RepeatConfig) -> Self {
        Self {
            config,
            active_dir: 0,
            last_tick_ms: 0,
            in_initial_delay: false,
            repeat_count: 0,
        }
    }

    /// Current repeat configuration.
    #[inline]
    pub const fn config(&self) -> RepeatConfig {
        self.config
    }

    /// Replaces the repeat configuration.
    #[inline]
    pub fn set_config(&mut self, config: RepeatConfig) {
        self.config = config;
    }

    /// Returns `true` when a key or encoder direction is currently held.
    #[inline]
    pub const fn is_active(&self) -> bool {
        self.active_dir != 0
    }

    /// Currently held direction (`0` when idle).
    #[inline]
    pub const fn active_dir(&self) -> i32 {
        self.active_dir
    }

    /// Number of auto-repeat ticks emitted since the current hold began.
    #[inline]
    pub const fn repeat_count(&self) -> u32 {
        self.repeat_count
    }

    /// Registers a press in `dir` at `now_ms`.
    ///
    /// - `dir == 0` releases any active hold and returns `0`.
    /// - Changing direction resets the delay/acceleration state and immediately returns `dir`.
    /// - Calling again with the same active direction returns `0` without resetting the timer.
    pub fn press(&mut self, dir: i32, now_ms: u32) -> i32 {
        if dir == 0 {
            self.release();
            return 0;
        }
        if self.active_dir == dir {
            return 0;
        }
        self.active_dir = dir;
        self.last_tick_ms = now_ms;
        self.in_initial_delay = true;
        self.repeat_count = 0;
        dir
    }

    /// Releases the currently held key or encoder direction.
    #[inline]
    pub fn release(&mut self) {
        self.active_dir = 0;
        self.in_initial_delay = false;
        self.repeat_count = 0;
    }

    /// Advances the repeat timer to `now_ms` and returns the accumulated signed step delta.
    pub fn update(&mut self, now_ms: u32) -> i32 {
        if self.active_dir == 0
            || self.config.interval_ms == 0
            || self.config.max_catchup_steps == 0
        {
            return 0;
        }

        let mut elapsed = elapsed_ms(now_ms, self.last_tick_ms);
        let mut total = 0i32;
        let mut emitted = 0u16;

        while emitted < self.config.max_catchup_steps {
            if self.in_initial_delay {
                if elapsed < self.config.initial_delay_ms {
                    break;
                }
                elapsed -= self.config.initial_delay_ms;
                self.last_tick_ms = self.last_tick_ms.wrapping_add(self.config.initial_delay_ms);
                self.in_initial_delay = false;
                total = total.saturating_add(self.next_step_delta());
                emitted += 1;
            } else {
                if elapsed < self.config.interval_ms {
                    break;
                }
                elapsed -= self.config.interval_ms;
                self.last_tick_ms = self.last_tick_ms.wrapping_add(self.config.interval_ms);
                total = total.saturating_add(self.next_step_delta());
                emitted += 1;
            }
        }

        // Drop excessive backlog after hitting the catch-up cap to avoid lingering bursts.
        if emitted == self.config.max_catchup_steps
            && !self.in_initial_delay
            && elapsed >= self.config.interval_ms
        {
            self.last_tick_ms = now_ms;
        }

        total
    }

    #[inline]
    fn next_step_delta(&mut self) -> i32 {
        let max_step = self.config.max_accel_step.max(1);
        let mag = if self.config.accel_after_steps == 0 {
            1
        } else {
            let bonus = (self.repeat_count / u32::from(self.config.accel_after_steps))
                .min((max_step - 1) as u32) as i32;
            1 + bonus
        };
        self.repeat_count = self.repeat_count.saturating_add(1);
        self.active_dir.saturating_mul(mag)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn replay_hold(config: RepeatConfig, start_ms: u32, timestamps: &[u32]) -> i32 {
        let mut r = KeyRepeater::new(config);
        let mut total = r.press(1, start_ms);
        for &t in timestamps {
            total = total.saturating_add(r.update(t));
        }
        r.release();
        total
    }

    #[test]
    fn frame_rate_independent_30_60_and_jitter() {
        let cfg = RepeatConfig {
            initial_delay_ms: 400,
            interval_ms: 100,
            max_accel_step: 1,
            accel_after_steps: 0,
            max_catchup_steps: 4,
        };

        let ts_60: [u32; 60] = core::array::from_fn(|i| ((i + 1) as u32 * 1000) / 60);
        let ts_30: [u32; 30] = core::array::from_fn(|i| ((i + 1) as u32 * 1000) / 30);
        let ts_jitter: [u32; 14] = [7, 45, 90, 180, 260, 399, 405, 495, 510, 620, 750, 810, 930, 1000];

        let steps_60 = replay_hold(cfg, 0, &ts_60);
        let steps_30 = replay_hold(cfg, 0, &ts_30);
        let steps_jitter = replay_hold(cfg, 0, &ts_jitter);

        assert_eq!(steps_60, 8);
        assert_eq!(steps_30, 8);
        assert_eq!(steps_jitter, 8);
    }

    #[test]
    fn release_reverse_wraparound_and_disabled() {
        let cfg = RepeatConfig {
            initial_delay_ms: 200,
            interval_ms: 100,
            max_accel_step: 3,
            accel_after_steps: 2,
            max_catchup_steps: 4,
        };

        // Wraparound around u32::MAX
        let start = u32::MAX - 150;
        let mut r = KeyRepeater::new(cfg);
        let mut total = r.press(1, start);
        total += r.update(start.wrapping_add(199));
        assert_eq!(total, 1);
        total += r.update(start.wrapping_add(200));
        assert_eq!(total, 2);
        total += r.update(start.wrapping_add(300));
        assert_eq!(total, 3);
        // After 2 repeats, acceleration steps up to 2.
        total += r.update(start.wrapping_add(400));
        assert_eq!(total, 5);

        // Reverse direction resets delay and acceleration.
        assert_eq!(r.press(-1, start.wrapping_add(450)), -1);
        assert_eq!(r.update(start.wrapping_add(649)), 0);
        assert_eq!(r.update(start.wrapping_add(650)), -1);

        // Release stops repeats.
        r.release();
        assert!(!r.is_active());
        assert_eq!(r.update(start.wrapping_add(2000)), 0);

        // Disabled repeat only emits initial press.
        let mut disabled = KeyRepeater::new(RepeatConfig::disabled());
        assert_eq!(disabled.press(1, 0), 1);
        assert_eq!(disabled.update(5000), 0);
        assert_eq!(disabled.repeat_count(), 0);
    }

    #[test]
    fn catchup_is_capped_and_drops_backlog() {
        let cfg = RepeatConfig {
            initial_delay_ms: 100,
            interval_ms: 50,
            max_accel_step: 1,
            accel_after_steps: 0,
            max_catchup_steps: 3,
        };
        let mut r = KeyRepeater::new(cfg);
        assert_eq!(r.press(1, 0), 1);
        // Huge jump: should emit at most 3 repeat ticks and drop excess backlog.
        assert_eq!(r.update(5000), 3);
        // Next tick 10ms later must not burst remaining backlog.
        assert_eq!(r.update(5010), 0);
        // Normal interval after reset fires once.
        assert_eq!(r.update(5050), 1);
    }
}
