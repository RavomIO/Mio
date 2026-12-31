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

/// How the currently focused widget most recently obtained focus (inspired by egui `focused_via`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum FocusOrigin {
    /// Initial/unspecified focus (e.g. startup default before any user interaction).
    #[default]
    None,
    /// Focus moved or confirmed via keypad/encoder/keyboard navigation.
    Keyboard,
    /// Focus interaction via touch/pointer press or click.
    Pointer,
    /// Focus restored or directed programmatically (e.g. agent/app code).
    Programmatic,
}

impl FocusOrigin {
    /// Whether a visible focus ring / navigation hint should be rendered.
    ///
    /// Shows the ring for `Keyboard` focus, or always when `force_visible` is true
    /// (e.g. accessibility mode). `Pointer`, `None`, and `Programmatic` do not display
    /// a persistent keyboard focus ring by default.
    #[inline]
    pub const fn shows_focus_ring(self, force_visible: bool) -> bool {
        force_visible || matches!(self, Self::Keyboard)
    }
}

/// Per-frame aggregated input snapshot produced by [`InputTracker::poll_frame`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct FrameInput {
    /// Immediate-mode widget input snapshot for [`Ui::new`](crate::Ui::new).
    pub ui: Input,
    /// Currently focused widget index.
    pub focus_index: usize,
    /// Most recent effective source of focus (used to decide focus ring visibility).
    pub focus_origin: FocusOrigin,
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

impl FrameInput {
    /// Returns a copy containing only persistent input state (`pointer`, `pointer_down`,
    /// `focus_index`, `agent_state`) with all one-shot events and deltas cleared.
    #[inline]
    pub const fn persistent_state(&self) -> Self {
        Self {
            focus_origin: FocusOrigin::None,
            ui: Input {
                pointer: self.ui.pointer,
                pointer_down: self.ui.pointer_down,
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
        }
    }

    /// Returns `true` if any one-shot event or non-zero delta is pending consumption.
    #[inline]
    pub const fn has_events(&self) -> bool {
        self.ui.pointer_clicked
            || self.ui.confirm
            || self.adjust_delta != 0
            || self.interacted
            || self.redraw_requested
            || self.quit_requested
            || self.voice_intent.is_some()
            || self.gesture.is_some()
            || self.agent_context.is_some()
    }

    /// Moves all one-shot events and deltas out of `self` for the update phase while keeping
    /// persistent state (`pointer`, `pointer_down`, `focus_index`, `agent_state`) intact for
    /// repeated measure passes, multi-strip rendering, and subsequent frames.
    #[inline]
    pub fn take_events(&mut self) -> Self {
        let taken = *self;
        *self = self.persistent_state();
        taken
    }

    /// Merges a later input batch `next` into `self` while preserving event ordering.
    ///
    /// - Persistent state (`pointer_down`, `focus_index`, `agent_state`) updates from `next`;
    ///   `ui.pointer` is updated when `next.ui.pointer` is `Some`.
    /// - `adjust_delta` accumulates with saturation.
    /// - One-shot boolean flags (`pointer_clicked`, `confirm`, `interacted`, `redraw_requested`,
    ///   `quit_requested`) are combined with logical OR.
    /// - Latest semantic events (`voice_intent`/`voice_confidence`, `gesture`, `agent_context`)
    ///   from `next` override earlier values when present.
    pub fn merge(&mut self, next: Self) {
        if next.ui.pointer.is_some() {
            self.ui.pointer = next.ui.pointer;
        }
        self.ui.pointer_down = next.ui.pointer_down;
        self.ui.pointer_clicked |= next.ui.pointer_clicked;
        self.ui.confirm |= next.ui.confirm;
        self.focus_index = next.focus_index;
        self.adjust_delta = self.adjust_delta.saturating_add(next.adjust_delta);
        self.interacted |= next.interacted;
        self.redraw_requested |= next.redraw_requested;
        self.quit_requested |= next.quit_requested;
        if next.voice_intent.is_some() {
            self.voice_intent = next.voice_intent;
            self.voice_confidence = next.voice_confidence;
        }
        if next.gesture.is_some() {
            self.gesture = next.gesture;
        }
        if next.agent_context.is_some() {
            self.agent_context = next.agent_context;
        }
        self.agent_state = next.agent_state;
    }
}

/// Result of polling a bounded number of events for one frame via [`InputTracker::poll_frame_budgeted`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct FrameInputPoll {
    /// Aggregated input snapshot for the events polled in this call.
    pub input: FrameInput,
    /// Number of [`PalEvent`]s consumed from the source in this call.
    pub processed: usize,
    /// True if polling stopped because `max_events` was reached rather than the source returning `None`.
    pub exhausted: bool,
}

/// Zero-allocation stateful tracker converting discrete [`PalEvent`]s into per-frame [`FrameInput`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InputTracker {
    pointer: Option<(i32, i32)>,
    pointer_down: bool,
    focus_index: usize,
    focusable_count: usize,
    focus_origin: FocusOrigin,
    force_focus_ring: bool,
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
            focus_origin: FocusOrigin::None,
            force_focus_ring: false,
            agent_state: AgentState::Idle,
        }
    }

    /// Current focused widget index.
    #[inline]
    pub const fn focus_index(&self) -> usize {
        self.focus_index
    }

    /// Most recent effective source of focus.
    #[inline]
    pub const fn focus_origin(&self) -> FocusOrigin {
        self.focus_origin
    }

    /// Whether a visible focus ring / navigation hint should be shown for the current focus state.
    #[inline]
    pub const fn shows_focus_ring(&self) -> bool {
        self.focus_origin.shows_focus_ring(self.force_focus_ring)
    }

    /// Enables or disables forced focus ring display (e.g. accessibility mode).
    ///
    /// This only affects the visual decoration query [`Self::shows_focus_ring`];
    /// it never changes [`Self::focus_index`], widget values, or click state.
    #[inline]
    pub fn set_force_focus_ring(&mut self, force: bool) {
        self.force_focus_ring = force;
    }

    /// Programmatically sets/restores focus to `index` (wrapped when `focusable_count > 0`)
    /// and records [`FocusOrigin::Programmatic`].
    #[inline]
    pub fn set_focus_programmatic(&mut self, index: usize) {
        self.focus_index = if self.focusable_count > 0 {
            index % self.focusable_count
        } else {
            index
        };
        self.focus_origin = FocusOrigin::Programmatic;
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

    #[inline]
    fn begin_frame(&self) -> FrameInput {
        FrameInput {
            ui: Input {
                pointer: self.pointer,
                pointer_down: self.pointer_down,
                pointer_clicked: false,
                confirm: false,
            },
            focus_index: self.focus_index,
            focus_origin: self.focus_origin,
            adjust_delta: 0,
            interacted: false,
            redraw_requested: false,
            quit_requested: false,
            voice_intent: None,
            voice_confidence: 0,
            gesture: None,
            agent_context: None,
            agent_state: self.agent_state,
        }
    }

    #[inline]
    fn finish_frame(&self, out: &mut FrameInput) {
        out.ui.pointer = self.pointer;
        out.ui.pointer_down = self.pointer_down;
        out.focus_index = self.focus_index;
        out.agent_state = self.agent_state;
    }

    /// Drains all pending [`PalEvent`]s from `pal` and returns the aggregated [`FrameInput`].
    pub fn poll_frame<P: Pal>(&mut self, pal: &mut P) -> Result<FrameInput, P::InputError> {
        let mut out = self.begin_frame();

        while let Some(ev) = pal.poll_event()? {
            self.apply_event(ev, &mut out);
        }

        out.ui.pointer = self.pointer;
        out.ui.pointer_down = self.pointer_down;
        out.focus_index = self.focus_index;
        out.focus_origin = self.focus_origin;
        out.agent_state = self.agent_state;
        self.finish_frame(&mut out);
        Ok(out)
    }

    /// Drains up to `max_events` pending [`PalEvent`]s from `pal` and returns the
    /// aggregated [`FrameInput`] along with the consumed count and budget exhaustion flag.
    ///
    /// When `max_events == 0`, `pal.poll_event()` is not called and this returns
    /// `processed: 0, exhausted: true`.
    pub fn poll_frame_budgeted<P: Pal>(
        &mut self,
        pal: &mut P,
        max_events: usize,
    ) -> Result<FrameInputPoll, P::InputError> {
        let mut out = self.begin_frame();
        let mut processed = 0usize;
        let mut exhausted = false;

        loop {
            if processed >= max_events {
                exhausted = true;
                break;
            }
            match pal.poll_event()? {
                Some(ev) => {
                    self.apply_event(ev, &mut out);
                    processed += 1;
                }
                None => break,
            }
        }

        self.finish_frame(&mut out);
        Ok(FrameInputPoll {
            input: out,
            processed,
            exhausted,
        })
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
                    self.focus_origin = FocusOrigin::Pointer;
                    out.interacted = true;
                }
            }
            PalEvent::PointerUp { x, y } => {
                self.pointer = Some((x, y));
                if self.pointer_down {
                    self.pointer_down = false;
                    self.focus_origin = FocusOrigin::Pointer;
                    out.ui.pointer_clicked = true;
                }
                out.interacted = true;
            }
            PalEvent::FocusNext => {
                self.step_focus_next();
                self.focus_origin = FocusOrigin::Keyboard;
                out.interacted = true;
            }
            PalEvent::FocusPrev => {
                self.step_focus_prev();
                self.focus_origin = FocusOrigin::Keyboard;
                out.interacted = true;
            }
            PalEvent::Adjust(delta) => {
                if delta != 0 {
                    out.adjust_delta = out.adjust_delta.saturating_add(delta);
                    self.focus_origin = FocusOrigin::Keyboard;
                    out.interacted = true;
                }
            }
            PalEvent::Confirm => {
                out.ui.confirm = true;
                self.focus_origin = FocusOrigin::Keyboard;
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
                    VoiceIntent::NavigateNext => {
                        self.step_focus_next();
                        self.focus_origin = FocusOrigin::Keyboard;
                    }
                    VoiceIntent::NavigatePrev => {
                        self.step_focus_prev();
                        self.focus_origin = FocusOrigin::Keyboard;
                    }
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
                        self.set_focus_programmatic(idx);
                    }
                    AgentContext::SuggestAction(_) | AgentContext::ContextTag(_) => {}
                }
            }
        }
        out.ui.pointer = self.pointer;
        out.ui.pointer_down = self.pointer_down;
        out.focus_index = self.focus_index;
        out.focus_origin = self.focus_origin;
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

/// Polling policy for [`MergedInput`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MergedInputPolicy {
    /// Always polls `primary` before `secondary` (default, backward-compatible).
    #[default]
    PrimaryFirst,
    /// Alternates preferred source after each delivered event to prevent starvation.
    RoundRobin,
    /// Polls `primary` at most `max_consecutive` times in a row before checking `secondary`.
    /// A value of `0` is treated as `1`.
    PrimaryQuota(u8),
}

/// Zero-allocation [`InputSource`] multiplexer combining two decoupled input sources
/// (e.g. physical GPIO keypad + voice/NPU semantic event source).
///
/// Defaults to [`MergedInputPolicy::PrimaryFirst`], polling `primary` before `secondary`.
#[derive(Debug, Clone, Copy, Default)]
pub struct MergedInput<A, B> {
    primary: A,
    secondary: B,
    policy: MergedInputPolicy,
    prefer_secondary: bool,
    primary_streak: u8,
}

impl<A, B> MergedInput<A, B> {
    /// Creates a composite input source polling `primary` before `secondary`.
    pub const fn new(primary: A, secondary: B) -> Self {
        Self::with_policy(primary, secondary, MergedInputPolicy::PrimaryFirst)
    }

    /// Creates a composite input source with an explicit polling [`MergedInputPolicy`].
    pub const fn with_policy(primary: A, secondary: B, policy: MergedInputPolicy) -> Self {
        Self {
            primary,
            secondary,
            policy,
            prefer_secondary: false,
            primary_streak: 0,
        }
    }

    /// Returns the active polling policy.
    #[inline]
    pub const fn policy(&self) -> MergedInputPolicy {
        self.policy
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
        match self.policy {
            MergedInputPolicy::PrimaryFirst => {
                if let Some(ev) = self.primary.poll_event()? {
                    return Ok(Some(ev));
                }
                self.secondary.poll_event()
            }
            MergedInputPolicy::RoundRobin => {
                if self.prefer_secondary {
                    if let Some(ev) = self.secondary.poll_event()? {
                        self.prefer_secondary = false;
                        return Ok(Some(ev));
                    }
                    if let Some(ev) = self.primary.poll_event()? {
                        self.prefer_secondary = true;
                        return Ok(Some(ev));
                    }
                    Ok(None)
                } else {
                    if let Some(ev) = self.primary.poll_event()? {
                        self.prefer_secondary = true;
                        return Ok(Some(ev));
                    }
                    if let Some(ev) = self.secondary.poll_event()? {
                        self.prefer_secondary = false;
                        return Ok(Some(ev));
                    }
                    Ok(None)
                }
            }
            MergedInputPolicy::PrimaryQuota(limit) => {
                let quota = limit.max(1);
                if self.primary_streak >= quota {
                    if let Some(ev) = self.secondary.poll_event()? {
                        self.primary_streak = 0;
                        return Ok(Some(ev));
                    }
                    if let Some(ev) = self.primary.poll_event()? {
                        self.primary_streak = quota;
                        return Ok(Some(ev));
                    }
                    self.primary_streak = 0;
                    Ok(None)
                } else {
                    if let Some(ev) = self.primary.poll_event()? {
                        self.primary_streak = self.primary_streak.saturating_add(1);
                        return Ok(Some(ev));
                    }
                    self.primary_streak = 0;
                    self.secondary.poll_event()
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn take_events_preserves_persistent_state_across_measure_and_strips() {
        let mut frame = FrameInput {
            focus_origin: FocusOrigin::None,
            ui: Input {
                pointer: Some((24, 16)),
                pointer_down: true,
                pointer_clicked: true,
                confirm: true,
            },
            focus_index: 2,
            adjust_delta: 3,
            interacted: true,
            redraw_requested: true,
            quit_requested: true,
            voice_intent: Some(VoiceIntent::Confirm),
            voice_confidence: 92,
            gesture: Some(GestureKind::Tap),
            agent_context: Some(AgentContext::FocusTarget(2)),
            agent_state: AgentState::Listening,
        };

        assert!(frame.has_events());

        let update = frame.take_events();
        assert!(update.has_events());
        assert_eq!(update.ui.pointer, Some((24, 16)));
        assert!(update.ui.pointer_down);
        assert!(update.ui.pointer_clicked);
        assert!(update.ui.confirm);
        assert_eq!(update.adjust_delta, 3);
        assert!(update.interacted);
        assert!(update.redraw_requested);
        assert!(update.quit_requested);
        assert_eq!(update.voice_intent, Some(VoiceIntent::Confirm));
        assert_eq!(update.voice_confidence, 92);
        assert_eq!(update.gesture, Some(GestureKind::Tap));
        assert_eq!(update.agent_context, Some(AgentContext::FocusTarget(2)));
        assert_eq!(update.agent_state, AgentState::Listening);

        // Repeated measure passes and multi-strip rendering read `frame` after `take_events`.
        assert!(!frame.has_events());
        assert_eq!(frame.ui.pointer, Some((24, 16)));
        assert!(frame.ui.pointer_down);
        assert_eq!(frame.focus_index, 2);
        assert_eq!(frame.agent_state, AgentState::Listening);
        assert!(!frame.ui.pointer_clicked);
        assert!(!frame.ui.confirm);
        assert_eq!(frame.adjust_delta, 0);
        assert!(!frame.interacted);
        assert!(!frame.redraw_requested);
        assert!(!frame.quit_requested);
        assert_eq!(frame.voice_intent, None);
        assert_eq!(frame.voice_confidence, 0);
        assert_eq!(frame.gesture, None);
        assert_eq!(frame.agent_context, None);

        // Second consume yields no one-shot events while held state stays visible.
        let second_pass = frame.take_events();
        assert!(!second_pass.has_events());
        assert!(second_pass.ui.pointer_down);
        assert!(!second_pass.ui.pointer_clicked);
        assert_eq!(second_pass.adjust_delta, 0);
    }

    #[test]
    fn merge_batches_preserves_event_order_and_accumulates_deltas() {
        let mut first = FrameInput {
            focus_origin: FocusOrigin::None,
            ui: Input {
                pointer: Some((10, 20)),
                pointer_down: true,
                pointer_clicked: false,
                confirm: false,
            },
            focus_index: 1,
            adjust_delta: 2,
            interacted: true,
            redraw_requested: false,
            quit_requested: false,
            voice_intent: Some(VoiceIntent::Wake),
            voice_confidence: 60,
            gesture: Some(GestureKind::Tap),
            agent_context: Some(AgentContext::StateChanged(AgentState::Listening)),
            agent_state: AgentState::Listening,
        };

        let second = FrameInput {
            focus_origin: FocusOrigin::None,
            ui: Input {
                pointer: None,
                pointer_down: false,
                pointer_clicked: true,
                confirm: true,
            },
            focus_index: 3,
            adjust_delta: -5,
            interacted: true,
            redraw_requested: true,
            quit_requested: false,
            voice_intent: Some(VoiceIntent::Cancel),
            voice_confidence: 88,
            gesture: None,
            agent_context: Some(AgentContext::StateChanged(AgentState::Thinking)),
            agent_state: AgentState::Thinking,
        };

        first.merge(second);

        assert_eq!(first.ui.pointer, Some((10, 20)));
        assert!(!first.ui.pointer_down);
        assert!(first.ui.pointer_clicked);
        assert!(first.ui.confirm);
        assert_eq!(first.focus_index, 3);
        assert_eq!(first.adjust_delta, -3);
        assert!(first.interacted);
        assert!(first.redraw_requested);
        assert!(!first.quit_requested);
        assert_eq!(first.voice_intent, Some(VoiceIntent::Cancel));
        assert_eq!(first.voice_confidence, 88);
        assert_eq!(first.gesture, Some(GestureKind::Tap));
        assert_eq!(
            first.agent_context,
            Some(AgentContext::StateChanged(AgentState::Thinking))
        );
        assert_eq!(first.agent_state, AgentState::Thinking);
    }
}

/// Reason an active pointer capture was cancelled before committing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum PointerCancelReason {
    /// A modal dialog or popup interrupted the active press/drag.
    ModalInterrupt,
    /// The device or window lost focus while the pointer was held.
    FocusLost,
    /// The captured widget was removed (e.g. page closed while pressed).
    WidgetRemoved,
    /// Explicit caller-initiated cancellation.
    Explicit,
}

/// High-level pointer sequence event routed through [`PointerCapture`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum PointerEventKind {
    /// Pointer pressed on `target` at `(x, y)`.
    Down { target: u32, x: i32, y: i32 },
    /// Pointer moved to `(x, y)`.
    Move { x: i32, y: i32 },
    /// Pointer released at `(x, y)` (over optional `target`).
    Up { target: Option<u32>, x: i32, y: i32 },
    /// Pointer sequence cancelled for `reason`.
    Cancel(PointerCancelReason),
}

/// Dispatch result produced by [`PointerCapture`] for a single pointer event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum PointerDispatch {
    /// No active capture owns this event; no widget commit should occur.
    Ignored,
    /// `target` acquired capture for a new press sequence.
    Captured { target: u32, x: i32, y: i32 },
    /// The captured `target` received a move update.
    Moved { target: u32, x: i32, y: i32 },
    /// The captured `target` committed on release (at most once per press sequence).
    Committed { target: u32, x: i32, y: i32 },
    /// The captured `target` was cancelled and released without committing.
    Cancelled {
        target: u32,
        reason: PointerCancelReason,
    },
}

/// Zero-heap `#![no_std]` pointer capture and cancellation state machine.
///
/// Ensures that once a press sequence captures a target (such as a slider), dragging across
/// neighboring/background buttons never triggers them, modal interrupts / focus loss / widget
/// removal emit an explicit cancellation, and each press sequence commits at most once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct PointerCapture {
    active: Option<u32>,
    generation: u32,
    committed_this_seq: bool,
    last_pos: Option<(i32, i32)>,
}

impl PointerCapture {
    /// Creates an idle capture tracker with no active owner.
    #[inline]
    pub const fn new() -> Self {
        Self {
            active: None,
            generation: 0,
            committed_this_seq: false,
            last_pos: None,
        }
    }

    /// Returns the currently captured target ID, if any.
    #[inline]
    pub const fn active(&self) -> Option<u32> {
        self.active
    }

    /// Returns `(target_id, generation)` when a target currently holds capture.
    #[inline]
    pub const fn capture_id(&self) -> Option<(u32, u32)> {
        match self.active {
            Some(target) => Some((target, self.generation)),
            None => None,
        }
    }

    /// Returns `true` if any target currently holds pointer capture.
    #[inline]
    pub const fn is_captured(&self) -> bool {
        self.active.is_some()
    }

    /// Returns `true` if `target` currently holds pointer capture.
    #[inline]
    pub const fn is_captured_by(&self, target: u32) -> bool {
        matches!(self.active, Some(active) if active == target)
    }

    /// Starts a new capture sequence owned by `target` at `(x, y)`.
    pub fn begin(&mut self, target: u32, x: i32, y: i32) -> PointerDispatch {
        self.generation = self.generation.wrapping_add(1);
        self.active = Some(target);
        self.committed_this_seq = false;
        self.last_pos = Some((x, y));
        PointerDispatch::Captured { target, x, y }
    }

    /// Forwards a move event to the currently captured target, if any.
    pub fn move_to(&mut self, x: i32, y: i32) -> PointerDispatch {
        match self.active {
            Some(target) => {
                self.last_pos = Some((x, y));
                PointerDispatch::Moved { target, x, y }
            }
            None => PointerDispatch::Ignored,
        }
    }

    /// Ends the current capture sequence on release.
    ///
    /// Release ownership always belongs to the captured target (ignoring `release_target`),
    /// preventing background buttons from firing when a drag ends over them. Each sequence
    /// emits [`PointerDispatch::Committed`] at most once.
    pub fn end(&mut self, _release_target: Option<u32>, x: i32, y: i32) -> PointerDispatch {
        let Some(target) = self.active.take() else {
            return PointerDispatch::Ignored;
        };
        self.last_pos = Some((x, y));
        if self.committed_this_seq {
            return PointerDispatch::Ignored;
        }
        self.committed_this_seq = true;
        PointerDispatch::Committed { target, x, y }
    }

    /// Cancels the active capture for `reason` without committing.
    pub fn cancel(&mut self, reason: PointerCancelReason) -> PointerDispatch {
        let Some(target) = self.active.take() else {
            return PointerDispatch::Ignored;
        };
        self.committed_this_seq = false;
        PointerDispatch::Cancelled { target, reason }
    }

    /// Cancels capture if `widget_id` is the current owner (e.g. page closed while pressed).
    pub fn on_widget_removed(&mut self, widget_id: u32) -> PointerDispatch {
        if self.active == Some(widget_id) {
            self.cancel(PointerCancelReason::WidgetRemoved)
        } else {
            PointerDispatch::Ignored
        }
    }

    /// Cancels any active capture because a modal dialog/popup interrupted input.
    #[inline]
    pub fn on_modal_interrupt(&mut self) -> PointerDispatch {
        self.cancel(PointerCancelReason::ModalInterrupt)
    }

    /// Cancels any active capture because the device or window lost focus.
    #[inline]
    pub fn on_focus_lost(&mut self) -> PointerDispatch {
        self.cancel(PointerCancelReason::FocusLost)
    }

    /// Routes a single [`PointerEventKind`] through the capture state machine.
    pub fn dispatch(&mut self, event: PointerEventKind) -> PointerDispatch {
        match event {
            PointerEventKind::Down { target, x, y } => self.begin(target, x, y),
            PointerEventKind::Move { x, y } => self.move_to(x, y),
            PointerEventKind::Up { target, x, y } => self.end(target, x, y),
            PointerEventKind::Cancel(reason) => self.cancel(reason),
        }
    }
}

#[cfg(test)]
mod pointer_capture_tests {
    use super::*;

    const SLIDER: u32 = 1;
    const BG_BUTTON: u32 = 2;

    #[test]
    fn drag_out_and_back_commits_slider_once_without_triggering_button() {
        let mut cap = PointerCapture::new();
        assert_eq!(
            cap.dispatch(PointerEventKind::Down {
                target: SLIDER,
                x: 10,
                y: 20,
            }),
            PointerDispatch::Captured {
                target: SLIDER,
                x: 10,
                y: 20,
            }
        );
        let id = cap.capture_id();
        assert_eq!(id, Some((SLIDER, 1)));
        assert!(cap.is_captured_by(SLIDER));
        assert!(!cap.is_captured_by(BG_BUTTON));

        assert_eq!(
            cap.dispatch(PointerEventKind::Move { x: 80, y: 20 }),
            PointerDispatch::Moved {
                target: SLIDER,
                x: 80,
                y: 20,
            }
        );
        assert_eq!(
            cap.dispatch(PointerEventKind::Move { x: 30, y: 20 }),
            PointerDispatch::Moved {
                target: SLIDER,
                x: 30,
                y: 20,
            }
        );
        // Release reports BG_BUTTON underneath, but commit stays with SLIDER.
        assert_eq!(
            cap.dispatch(PointerEventKind::Up {
                target: Some(BG_BUTTON),
                x: 30,
                y: 20,
            }),
            PointerDispatch::Committed {
                target: SLIDER,
                x: 30,
                y: 20,
            }
        );
        assert!(!cap.is_captured());

        // Second release in the same sequence cannot commit again.
        assert_eq!(
            cap.dispatch(PointerEventKind::Up {
                target: Some(BG_BUTTON),
                x: 30,
                y: 20,
            }),
            PointerDispatch::Ignored
        );
    }

    #[test]
    fn modal_interrupt_cancels_and_blocks_commit() {
        let mut cap = PointerCapture::new();
        cap.begin(SLIDER, 10, 10);
        assert_eq!(
            cap.on_modal_interrupt(),
            PointerDispatch::Cancelled {
                target: SLIDER,
                reason: PointerCancelReason::ModalInterrupt,
            }
        );
        assert_eq!(
            cap.end(Some(SLIDER), 10, 10),
            PointerDispatch::Ignored
        );
    }

    #[test]
    fn focus_lost_cancels_and_blocks_commit() {
        let mut cap = PointerCapture::new();
        cap.begin(SLIDER, 10, 10);
        assert_eq!(
            cap.on_focus_lost(),
            PointerDispatch::Cancelled {
                target: SLIDER,
                reason: PointerCancelReason::FocusLost,
            }
        );
        assert_eq!(
            cap.end(Some(BG_BUTTON), 40, 10),
            PointerDispatch::Ignored
        );
    }

    #[test]
    fn widget_removed_cleans_up_only_matching_owner() {
        let mut cap = PointerCapture::new();
        cap.begin(SLIDER, 10, 10);
        assert_eq!(cap.on_widget_removed(BG_BUTTON), PointerDispatch::Ignored);
        assert!(cap.is_captured_by(SLIDER));

        assert_eq!(
            cap.on_widget_removed(SLIDER),
            PointerDispatch::Cancelled {
                target: SLIDER,
                reason: PointerCancelReason::WidgetRemoved,
            }
        );
        assert!(!cap.is_captured());
        assert_eq!(
            cap.end(Some(SLIDER), 10, 10),
            PointerDispatch::Ignored
        );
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
mod tests_extra {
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

#[cfg(test)]
mod tests_focus_origin {
    use super::*;

    #[test]
    fn focus_origin_touch_then_encoder() {
        let mut tracker = InputTracker::new();
        tracker.sync_focusable_count(3);
        let mut out = FrameInput::default();

        assert_eq!(tracker.focus_origin(), FocusOrigin::None);
        assert!(!tracker.shows_focus_ring());

        // Touch press switches origin to Pointer (no persistent keyboard focus ring).
        tracker.apply_event(PalEvent::PointerDown { x: 10, y: 12 }, &mut out);
        assert_eq!(tracker.focus_origin(), FocusOrigin::Pointer);
        assert_eq!(out.focus_origin, FocusOrigin::Pointer);
        assert!(!tracker.shows_focus_ring());

        // Encoder / keyboard navigation enables visible focus ring.
        tracker.apply_event(PalEvent::FocusNext, &mut out);
        assert_eq!(tracker.focus_index(), 1);
        assert_eq!(tracker.focus_origin(), FocusOrigin::Keyboard);
        assert_eq!(out.focus_origin, FocusOrigin::Keyboard);
        assert!(tracker.shows_focus_ring());
    }

    #[test]
    fn focus_origin_keyboard_then_pointer() {
        let mut tracker = InputTracker::new();
        tracker.sync_focusable_count(4);
        let mut out = FrameInput::default();

        tracker.apply_event(PalEvent::FocusNext, &mut out);
        assert_eq!(tracker.focus_index(), 1);
        assert_eq!(tracker.focus_origin(), FocusOrigin::Keyboard);
        assert!(tracker.shows_focus_ring());

        // Pointer down clears visible keyboard focus ring without resetting semantic focus index.
        tracker.apply_event(PalEvent::PointerDown { x: 20, y: 20 }, &mut out);
        assert_eq!(tracker.focus_index(), 1);
        assert_eq!(tracker.focus_origin(), FocusOrigin::Pointer);
        assert!(!tracker.shows_focus_ring());
    }

    #[test]
    fn focus_origin_programmatic_and_a11y_override() {
        let mut tracker = InputTracker::new();
        tracker.sync_focusable_count(3);
        let mut out = FrameInput::default();

        tracker.set_focus_programmatic(2);
        assert_eq!(tracker.focus_index(), 2);
        assert_eq!(tracker.focus_origin(), FocusOrigin::Programmatic);
        assert!(!tracker.shows_focus_ring());

        // Toggling accessibility mode only affects visual focus ring decoration.
        tracker.set_force_focus_ring(true);
        assert!(tracker.shows_focus_ring());
        assert_eq!(tracker.focus_index(), 2);
        assert_eq!(tracker.focus_origin(), FocusOrigin::Programmatic);
        assert!(!out.ui.pointer_clicked);
        assert!(!out.ui.confirm);
        assert_eq!(out.adjust_delta, 0);

        // Agent focus target also records Programmatic origin.
        tracker.apply_event(PalEvent::AgentContext(AgentContext::FocusTarget(4)), &mut out);
        assert_eq!(tracker.focus_index(), 1);
        assert_eq!(tracker.focus_origin(), FocusOrigin::Programmatic);
        assert!(tracker.shows_focus_ring());

        tracker.set_force_focus_ring(false);
        assert!(!tracker.shows_focus_ring());
        assert_eq!(tracker.focus_index(), 1);
    }
}
