//! `#![no_std]` zero-heap multi-track animation timeline with unified origin and synchronous cancel.
//!
//! Orchestrates multiple properties (position, opacity, focus, etc.) over a fixed-capacity track
//! table without dynamic allocation or floating-point arithmetic.

use super::{FixedEasing, Q16_ONE_I32, lerp_i32_q16};

/// Identifier for a track within a [`Timeline`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct TrackId(pub u16);

/// Error returned when adding a track to a [`Timeline`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum TimelineError {
    /// The fixed-capacity track table is full.
    Full,
    /// A referenced track identifier was not found.
    TrackNotFound,
}

/// Lifecycle state of a [`Timeline`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum TimelineState {
    /// Not yet started (or cleared).
    #[default]
    Idle,
    /// Actively advancing tracks toward completion.
    Running,
    /// All tracks completed and the final notification was queued.
    Completed,
    /// Cancelled before completion.
    Cancelled,
}

/// Event emitted by a [`Timeline`] during [`Timeline::advance`] or [`Timeline::cancel`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum TimelineEvent {
    /// A single track reached its end value (emitted at most once per run).
    TrackCompleted(TrackId),
    /// All tracks completed (emitted at most once per run).
    Completed,
    /// The timeline was cancelled while running (emitted at most once per run).
    Cancelled,
}

/// A single property track scheduled relative to the timeline's unified start timestamp.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimelineTrack {
    /// Caller-assigned track identifier.
    pub id: TrackId,
    /// Starting value in signed Q16 fixed-point format.
    pub from_q16: i32,
    /// Target value in signed Q16 fixed-point format.
    pub to_q16: i32,
    /// Delay from the timeline origin, in milliseconds.
    pub delay_ms: u32,
    /// Active duration of the track, in milliseconds (`0` snaps immediately at `delay_ms`).
    pub duration_ms: u32,
    /// Pure-integer easing curve.
    pub easing: FixedEasing,
    /// Current evaluated value in signed Q16 fixed-point format.
    pub value_q16: i32,
    /// Whether the track has reached its target in the current run.
    pub completed: bool,
    /// Whether the track was cancelled in the current run.
    pub cancelled: bool,
}

impl TimelineTrack {
    /// Returns the end offset of this track relative to the timeline origin (`delay_ms + duration_ms`).
    #[inline]
    #[must_use]
    pub const fn end_offset_ms(&self) -> u32 {
        self.delay_ms.saturating_add(self.duration_ms)
    }

    fn reset(&mut self) {
        self.value_q16 = self.from_q16;
        self.completed = false;
        self.cancelled = false;
    }
}

/// Fixed-capacity, zero-heap multi-track animation timeline.
///
/// All tracks share a single `origin_ms` timestamp passed to [`Self::start`] or [`Self::restart`].
/// Events are queued in a fixed `[Option<TimelineEvent>; EVENTS]` buffer and consumed via
/// [`Self::drain_events`].
pub struct Timeline<const TRACKS: usize, const EVENTS: usize = 16> {
    origin_ms: u32,
    last_now_ms: u32,
    state: TimelineState,
    reduced_motion: bool,
    completed_notified: bool,
    tracks: [Option<TimelineTrack>; TRACKS],
    track_count: usize,
    events: [Option<TimelineEvent>; EVENTS],
    event_count: usize,
}

impl<const TRACKS: usize, const EVENTS: usize> Default for Timeline<TRACKS, EVENTS> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const TRACKS: usize, const EVENTS: usize> Timeline<TRACKS, EVENTS> {
    /// Creates an empty, idle timeline.
    #[inline]
    #[must_use]
    pub const fn new() -> Self {
        Self {
            origin_ms: 0,
            last_now_ms: 0,
            state: TimelineState::Idle,
            reduced_motion: false,
            completed_notified: false,
            tracks: [None; TRACKS],
            track_count: 0,
            events: [None; EVENTS],
            event_count: 0,
        }
    }

    /// Enables or disables reduced-motion mode.
    ///
    /// When enabled, the next [`Self::advance`] jumps every active track straight to its end
    /// value and emits `TrackCompleted` + `Completed` notifications once.
    #[inline]
    pub fn set_reduced_motion(&mut self, enabled: bool) {
        self.reduced_motion = enabled;
    }

    /// Returns whether reduced-motion mode is enabled.
    #[inline]
    #[must_use]
    pub const fn reduced_motion(&self) -> bool {
        self.reduced_motion
    }

    /// Current lifecycle state.
    #[inline]
    #[must_use]
    pub const fn state(&self) -> TimelineState {
        self.state
    }

    /// Returns `true` only while the timeline is actively running.
    #[inline]
    #[must_use]
    pub const fn is_active(&self) -> bool {
        matches!(self.state, TimelineState::Running)
    }

    /// Returns the number of configured tracks.
    #[inline]
    #[must_use]
    pub const fn len(&self) -> usize {
        self.track_count
    }

    /// Returns `true` if no tracks have been added.
    #[inline]
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.track_count == 0
    }

    /// Returns the unified start timestamp in milliseconds.
    #[inline]
    #[must_use]
    pub const fn origin_ms(&self) -> u32 {
        self.origin_ms
    }

    /// Adds a track starting `delay_ms` after the unified timeline origin.
    pub fn push_track(
        &mut self,
        id: TrackId,
        from_q16: i32,
        to_q16: i32,
        delay_ms: u32,
        duration_ms: u32,
        easing: FixedEasing,
    ) -> Result<(), TimelineError> {
        if self.track_count >= TRACKS {
            return Err(TimelineError::Full);
        }
        self.tracks[self.track_count] = Some(TimelineTrack {
            id,
            from_q16,
            to_q16,
            delay_ms,
            duration_ms,
            easing,
            value_q16: from_q16,
            completed: false,
            cancelled: false,
        });
        self.track_count += 1;
        Ok(())
    }

    /// Adds a track scheduled to start immediately when `after` finishes.
    pub fn push_after(
        &mut self,
        after: TrackId,
        id: TrackId,
        from_q16: i32,
        to_q16: i32,
        duration_ms: u32,
        easing: FixedEasing,
    ) -> Result<(), TimelineError> {
        let delay_ms = self
            .track(after)
            .ok_or(TimelineError::TrackNotFound)?
            .end_offset_ms();
        self.push_track(id, from_q16, to_q16, delay_ms, duration_ms, easing)
    }

    /// Looks up a track by [`TrackId`].
    #[must_use]
    pub fn track(&self, id: TrackId) -> Option<&TimelineTrack> {
        self.tracks[..self.track_count]
            .iter()
            .filter_map(|slot| slot.as_ref())
            .find(|track| track.id == id)
    }

    /// Returns the current Q16 value of `id`, if present.
    #[must_use]
    pub fn value_q16(&self, id: TrackId) -> Option<i32> {
        self.track(id).map(|track| track.value_q16)
    }

    /// Starts (or restarts) the timeline at `origin_ms`, resetting all tracks and events.
    pub fn start(&mut self, origin_ms: u32) {
        self.restart(origin_ms);
    }

    /// Restarts the timeline from `origin_ms`, resetting all tracks to `from_q16` and clearing
    /// pending events and completion flags.
    pub fn restart(&mut self, origin_ms: u32) {
        self.origin_ms = origin_ms;
        self.last_now_ms = origin_ms;
        self.state = TimelineState::Running;
        self.completed_notified = false;
        self.event_count = 0;
        for track in self.tracks[..self.track_count].iter_mut().flatten() {
            track.reset();
        }
    }

    /// Synchronously cancels the timeline if it is currently running.
    ///
    /// Returns `true` if the state transitioned from `Running` to `Cancelled`.
    pub fn cancel(&mut self) -> bool {
        if self.state != TimelineState::Running {
            return false;
        }
        self.state = TimelineState::Cancelled;
        for track in self.tracks[..self.track_count].iter_mut().flatten() {
            if !track.completed {
                track.cancelled = true;
            }
        }
        self.push_event(TimelineEvent::Cancelled);
        true
    }

    /// Advances all tracks to `now_ms`.
    ///
    /// Returns `true` if any track value changed or the timeline transitioned to `Completed`
    /// during this call (indicating a redraw is needed). Once `Completed`, `Cancelled`, or `Idle`,
    /// subsequent calls return `false` and emit no events.
    pub fn advance(&mut self, now_ms: u32) -> bool {
        if self.state != TimelineState::Running {
            return false;
        }
        self.last_now_ms = now_ms;
        let elapsed_ms = now_ms.saturating_sub(self.origin_ms);

        let mut changed = false;
        let mut all_completed = true;
        let reduced_motion = self.reduced_motion;

        for idx in 0..self.track_count {
            let Some(mut track) = self.tracks[idx] else {
                continue;
            };
            if track.cancelled || track.completed {
                continue;
            }

            let prev_value = track.value_q16;
            if reduced_motion || elapsed_ms >= track.end_offset_ms() {
                track.value_q16 = track.to_q16;
                track.completed = true;
                self.tracks[idx] = Some(track);
                changed = true;
                self.push_event(TimelineEvent::TrackCompleted(track.id));
            } else if elapsed_ms >= track.delay_ms {
                let local_ms = elapsed_ms - track.delay_ms;
                let t_q16 = ((local_ms as u64).saturating_mul(Q16_ONE_I32 as u64)
                    / (track.duration_ms.max(1) as u64)) as u32;
                let eased = track.easing.at_signed(t_q16);
                track.value_q16 = lerp_i32_q16(track.from_q16, track.to_q16, eased);
                self.tracks[idx] = Some(track);
                if track.value_q16 != prev_value {
                    changed = true;
                }
                all_completed = false;
            } else {
                all_completed = false;
            }
        }

        if all_completed && !self.completed_notified {
            self.completed_notified = true;
            self.state = TimelineState::Completed;
            self.push_event(TimelineEvent::Completed);
            changed = true;
        }

        changed
    }

    /// Drains queued events into `out`, returning the number of events written.
    pub fn drain_events(&mut self, out: &mut [TimelineEvent]) -> usize {
        let count = out.len().min(self.event_count);
        for (dst, src) in out[..count].iter_mut().zip(self.events[..count].iter()) {
            if let Some(event) = src {
                *dst = *event;
            }
        }
        let remaining = self.event_count - count;
        for i in 0..remaining {
            self.events[i] = self.events[i + count];
        }
        for i in remaining..self.event_count {
            self.events[i] = None;
        }
        self.event_count = remaining;
        count
    }

    fn push_event(&mut self, event: TimelineEvent) {
        if self.event_count < EVENTS {
            self.events[self.event_count] = Some(event);
            self.event_count += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T_A: TrackId = TrackId(1);
    const T_B: TrackId = TrackId(2);
    const T_C: TrackId = TrackId(3);

    #[test]
    fn parallel_two_tracks_complete_once_and_settle() {
        let mut tl: Timeline<4> = Timeline::new();
        tl.push_track(T_A, 0, 100 * Q16_ONE_I32, 0, 100, FixedEasing::Linear)
            .unwrap();
        tl.push_track(T_B, 0, Q16_ONE_I32, 0, 200, FixedEasing::Linear)
            .unwrap();
        tl.start(1000);

        assert!(tl.advance(1050));
        assert_eq!(tl.value_q16(T_A), Some(50 * Q16_ONE_I32));
        assert_eq!(tl.value_q16(T_B), Some(Q16_ONE_I32 / 4));
        assert!(tl.is_active());

        let mut ev = [TimelineEvent::Completed; 8];
        assert_eq!(tl.drain_events(&mut ev), 0);

        assert!(tl.advance(1100));
        assert_eq!(tl.value_q16(T_A), Some(100 * Q16_ONE_I32));
        assert_eq!(tl.value_q16(T_B), Some(Q16_ONE_I32 / 2));
        assert_eq!(tl.drain_events(&mut ev), 1);
        assert_eq!(ev[0], TimelineEvent::TrackCompleted(T_A));
        assert!(tl.is_active());

        assert!(tl.advance(1200));
        assert_eq!(tl.value_q16(T_B), Some(Q16_ONE_I32));
        assert_eq!(tl.state(), TimelineState::Completed);
        assert_eq!(tl.drain_events(&mut ev), 2);
        assert_eq!(ev[0], TimelineEvent::TrackCompleted(T_B));
        assert_eq!(ev[1], TimelineEvent::Completed);

        // Settled: no extra refreshes or duplicate completion events.
        assert!(!tl.advance(1300));
        assert_eq!(tl.drain_events(&mut ev), 0);
    }

    #[test]
    fn sequential_three_segments() {
        let mut tl: Timeline<4> = Timeline::new();
        tl.push_track(T_A, 0, 10 * Q16_ONE_I32, 0, 100, FixedEasing::Linear)
            .unwrap();
        tl.push_after(T_A, T_B, 10 * Q16_ONE_I32, 20 * Q16_ONE_I32, 100, FixedEasing::Linear)
            .unwrap();
        tl.push_after(T_B, T_C, 20 * Q16_ONE_I32, 30 * Q16_ONE_I32, 100, FixedEasing::Linear)
            .unwrap();
        tl.start(0);

        assert!(tl.advance(50));
        assert_eq!(tl.value_q16(T_A), Some(5 * Q16_ONE_I32));
        assert_eq!(tl.value_q16(T_B), Some(10 * Q16_ONE_I32));
        assert_eq!(tl.value_q16(T_C), Some(20 * Q16_ONE_I32));

        assert!(tl.advance(150));
        assert_eq!(tl.value_q16(T_A), Some(10 * Q16_ONE_I32));
        assert_eq!(tl.value_q16(T_B), Some(15 * Q16_ONE_I32));
        assert_eq!(tl.value_q16(T_C), Some(20 * Q16_ONE_I32));

        assert!(tl.advance(300));
        assert_eq!(tl.value_q16(T_C), Some(30 * Q16_ONE_I32));
        assert_eq!(tl.state(), TimelineState::Completed);

        let mut ev = [TimelineEvent::Completed; 8];
        let n = tl.drain_events(&mut ev);
        assert_eq!(n, 4);
        assert_eq!(
            &ev[..n],
            &[
                TimelineEvent::TrackCompleted(T_A),
                TimelineEvent::TrackCompleted(T_B),
                TimelineEvent::TrackCompleted(T_C),
                TimelineEvent::Completed,
            ]
        );
        assert!(!tl.advance(400));
    }

    #[test]
    fn long_frame_skips_multiple_keyframes() {
        let mut tl: Timeline<4> = Timeline::new();
        tl.push_track(T_A, 0, 10, 0, 50, FixedEasing::Linear).unwrap();
        tl.push_after(T_A, T_B, 10, 20, 50, FixedEasing::Linear).unwrap();
        tl.push_after(T_B, T_C, 20, 30, 50, FixedEasing::Linear).unwrap();
        tl.start(100);

        // Single huge frame skips all three segments at once.
        assert!(tl.advance(1000));
        assert_eq!(tl.value_q16(T_A), Some(10));
        assert_eq!(tl.value_q16(T_B), Some(20));
        assert_eq!(tl.value_q16(T_C), Some(30));
        assert_eq!(tl.state(), TimelineState::Completed);

        let mut ev = [TimelineEvent::Completed; 8];
        let n = tl.drain_events(&mut ev);
        assert_eq!(n, 4);
        assert_eq!(ev[3], TimelineEvent::Completed);
        assert!(!tl.advance(1100));
    }

    #[test]
    fn cancel_and_restart() {
        let mut tl: Timeline<2> = Timeline::new();
        tl.push_track(T_A, 0, 100, 0, 100, FixedEasing::Linear).unwrap();
        tl.start(0);

        assert!(tl.advance(50));
        assert_eq!(tl.value_q16(T_A), Some(50));

        assert!(tl.cancel());
        assert_eq!(tl.state(), TimelineState::Cancelled);
        assert!(!tl.cancel()); // Idempotent.
        assert!(!tl.advance(100)); // No further updates after cancel.

        let mut ev = [TimelineEvent::Completed; 4];
        assert_eq!(tl.drain_events(&mut ev), 1);
        assert_eq!(ev[0], TimelineEvent::Cancelled);

        // Restart resets track value and completion state.
        tl.restart(500);
        assert_eq!(tl.state(), TimelineState::Running);
        assert_eq!(tl.value_q16(T_A), Some(0));
        assert!(tl.advance(600));
        assert_eq!(tl.value_q16(T_A), Some(100));
        assert_eq!(tl.state(), TimelineState::Completed);
        assert_eq!(tl.drain_events(&mut ev), 2);
        assert_eq!(ev[0], TimelineEvent::TrackCompleted(T_A));
        assert_eq!(ev[1], TimelineEvent::Completed);
    }

    #[test]
    fn zero_duration_and_reduced_motion() {
        let mut tl: Timeline<2> = Timeline::new();
        tl.push_track(T_A, 0, 42, 0, 0, FixedEasing::Linear).unwrap();
        tl.start(100);

        assert!(tl.advance(100));
        assert_eq!(tl.value_q16(T_A), Some(42));
        assert_eq!(tl.state(), TimelineState::Completed);
        assert!(!tl.advance(100));

        let mut ev = [TimelineEvent::Completed; 4];
        assert_eq!(tl.drain_events(&mut ev), 2);
        assert_eq!(ev[0], TimelineEvent::TrackCompleted(T_A));
        assert_eq!(ev[1], TimelineEvent::Completed);

        // Reduced motion completes a long delayed track immediately with one notification.
        let mut rm: Timeline<2> = Timeline::new();
        rm.set_reduced_motion(true);
        rm.push_track(T_A, 0, 100, 200, 500, FixedEasing::EaseOut)
            .unwrap();
        rm.start(0);
        assert!(rm.advance(0));
        assert_eq!(rm.value_q16(T_A), Some(100));
        assert_eq!(rm.state(), TimelineState::Completed);
        assert_eq!(rm.drain_events(&mut ev), 2);
        assert_eq!(ev[0], TimelineEvent::TrackCompleted(T_A));
        assert_eq!(ev[1], TimelineEvent::Completed);
        assert!(!rm.advance(1000));
    }
}
