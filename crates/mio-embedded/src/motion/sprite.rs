//! Interruptible, `#![no_std]`, zero-heap sprite frame player for discrete state transitions.
//!
//! The player only decides which frame identifier should be presented; frame assets may come from
//! regular icons, bitmap tables, or compressed sequences.

/// A single sprite frame definition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct SpriteFrame {
    /// Caller-defined frame identifier.
    pub id: u16,
    /// Display duration in milliseconds (must be `> 0`).
    pub duration_ms: u32,
}

impl SpriteFrame {
    /// Creates a new sprite frame with an identifier and duration in milliseconds.
    #[inline]
    #[must_use]
    pub const fn new(id: u16, duration_ms: u32) -> Self {
        Self { id, duration_ms }
    }
}

/// Playback direction for a [`SpritePlayer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum SpriteDirection {
    /// Advance from lower frame indices to higher indices.
    #[default]
    Forward,
    /// Advance from higher frame indices to lower indices.
    Reverse,
}

/// Loop behavior for a [`SpritePlayer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum SpriteLoop {
    /// Play once and stop on the terminal frame.
    Once,
    /// Loop continuously within the half-open index range `[start, end)`.
    Range { start: usize, end: usize },
}

/// Validation errors returned when constructing or interrupting a [`SpritePlayer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum SpriteError {
    /// The frame slice is empty.
    EmptyFrames,
    /// A frame has a zero duration.
    ZeroDuration { index: usize },
    /// The loop range is empty or out of bounds (`start >= end` or `end > frames.len()`).
    InvalidLoopRange,
}

/// Result of advancing a [`SpritePlayer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct SpriteStep {
    /// Index of the frame currently selected in the sequence.
    pub index: usize,
    /// Identifier of the frame currently selected.
    pub frame_id: u16,
    /// `true` if a refresh should be requested (initial presentation or frame ID changed).
    /// Consecutive indices sharing the same `frame_id` yield `changed == false`.
    pub changed: bool,
    /// `true` if a [`SpriteLoop::Once`] sequence has reached its final frame and stopped.
    pub finished: bool,
}

/// Interruptible sprite frame player with zero heap allocation.
#[derive(Debug, Clone, Copy)]
pub struct SpritePlayer<'a> {
    frames: &'a [SpriteFrame],
    loop_mode: SpriteLoop,
    direction: SpriteDirection,
    current: usize,
    last_frame_id: u16,
    elapsed_in_frame_ms: u32,
    finished: bool,
    has_presented: bool,
}

impl<'a> SpritePlayer<'a> {
    /// Creates a new [`SpritePlayer`], validating that frames are non-empty, all durations are
    /// non-zero, and any loop range is valid.
    pub fn new(
        frames: &'a [SpriteFrame],
        loop_mode: SpriteLoop,
        direction: SpriteDirection,
    ) -> Result<Self, SpriteError> {
        validate_sequence(frames, loop_mode)?;
        let current = match direction {
            SpriteDirection::Forward => 0,
            SpriteDirection::Reverse => frames.len() - 1,
        };
        Ok(Self {
            frames,
            loop_mode,
            direction,
            current,
            last_frame_id: frames[current].id,
            elapsed_in_frame_ms: 0,
            finished: false,
            has_presented: false,
        })
    }

    /// Returns the current frame index.
    #[inline]
    #[must_use]
    pub const fn current_index(&self) -> usize {
        self.current
    }

    /// Returns the current [`SpriteFrame`].
    #[inline]
    #[must_use]
    pub fn current_frame(&self) -> SpriteFrame {
        self.frames[self.current]
    }

    /// Returns the current frame identifier.
    #[inline]
    #[must_use]
    pub fn current_frame_id(&self) -> u16 {
        self.frames[self.current].id
    }

    /// Returns `true` if a [`SpriteLoop::Once`] sequence has finished.
    #[inline]
    #[must_use]
    pub const fn is_finished(&self) -> bool {
        self.finished
    }

    /// Returns the active [`SpriteDirection`].
    #[inline]
    #[must_use]
    pub const fn direction(&self) -> SpriteDirection {
        self.direction
    }

    /// Changes playback direction in place without resetting the current frame.
    #[inline]
    pub fn set_direction(&mut self, direction: SpriteDirection) {
        if self.direction != direction {
            self.direction = direction;
            self.finished = false;
        }
    }

    /// Restarts playback from the initial frame for the current direction.
    pub fn reset(&mut self) {
        self.current = match self.direction {
            SpriteDirection::Forward => 0,
            SpriteDirection::Reverse => self.frames.len() - 1,
        };
        self.last_frame_id = self.frames[self.current].id;
        self.elapsed_in_frame_ms = 0;
        self.finished = false;
        self.has_presented = false;
    }

    /// Interrupts playback and switches to a new validated sequence, loop mode, and direction.
    pub fn interrupt(
        &mut self,
        frames: &'a [SpriteFrame],
        loop_mode: SpriteLoop,
        direction: SpriteDirection,
    ) -> Result<(), SpriteError> {
        *self = Self::new(frames, loop_mode, direction)?;
        Ok(())
    }

    /// Advances playback by `dt_ms` milliseconds and returns the selected frame step.
    ///
    /// Large deltas that span multiple loop cycles are folded with modulo arithmetic in
    /// `O(frames.len())` time without overflowing.
    pub fn advance(&mut self, dt_ms: u32) -> SpriteStep {
        if !self.finished && dt_ms > 0 {
            let mut remaining = (self.elapsed_in_frame_ms as u64).saturating_add(dt_ms as u64);

            match self.loop_mode {
                SpriteLoop::Once => {
                    while remaining >= self.frames[self.current].duration_ms as u64 {
                        let dur = self.frames[self.current].duration_ms as u64;
                        match self.direction {
                            SpriteDirection::Forward => {
                                if self.current + 1 >= self.frames.len() {
                                    self.finished = true;
                                    remaining = 0;
                                    break;
                                }
                                remaining -= dur;
                                self.current += 1;
                            }
                            SpriteDirection::Reverse => {
                                if self.current == 0 {
                                    self.finished = true;
                                    remaining = 0;
                                    break;
                                }
                                remaining -= dur;
                                self.current -= 1;
                            }
                        }
                    }
                    self.elapsed_in_frame_ms = remaining as u32;
                }
                SpriteLoop::Range { start, end } => {
                    // Advance through any intro frames outside [start, end) first.
                    while !(self.current >= start && self.current < end) {
                        let dur = self.frames[self.current].duration_ms as u64;
                        if remaining < dur {
                            self.elapsed_in_frame_ms = remaining as u32;
                            return self.finish_step();
                        }
                        remaining -= dur;
                        match self.direction {
                            SpriteDirection::Forward => {
                                if self.current + 1 < end {
                                    self.current += 1;
                                } else {
                                    self.current = start;
                                }
                            }
                            SpriteDirection::Reverse => {
                                if self.current > start {
                                    self.current -= 1;
                                } else {
                                    self.current = end - 1;
                                }
                            }
                        }
                    }

                    // Fold multi-round late deltas inside the loop range in O(range_len).
                    let loop_total_ms: u64 = self.frames[start..end]
                        .iter()
                        .map(|f| f.duration_ms as u64)
                        .sum();
                    if loop_total_ms > 0 {
                        remaining %= loop_total_ms;
                    }

                    while remaining >= self.frames[self.current].duration_ms as u64 {
                        remaining -= self.frames[self.current].duration_ms as u64;
                        match self.direction {
                            SpriteDirection::Forward => {
                                self.current = if self.current + 1 < end {
                                    self.current + 1
                                } else {
                                    start
                                };
                            }
                            SpriteDirection::Reverse => {
                                self.current = if self.current > start {
                                    self.current - 1
                                } else {
                                    end - 1
                                };
                            }
                        }
                    }
                    self.elapsed_in_frame_ms = remaining as u32;
                }
            }
        }

        self.finish_step()
    }

    #[inline]
    fn finish_step(&mut self) -> SpriteStep {
        let frame_id = self.frames[self.current].id;
        let changed = !self.has_presented || frame_id != self.last_frame_id;
        self.has_presented = true;
        self.last_frame_id = frame_id;
        SpriteStep {
            index: self.current,
            frame_id,
            changed,
            finished: self.finished,
        }
    }
}

fn validate_sequence(frames: &[SpriteFrame], loop_mode: SpriteLoop) -> Result<(), SpriteError> {
    if frames.is_empty() {
        return Err(SpriteError::EmptyFrames);
    }
    for (index, frame) in frames.iter().enumerate() {
        if frame.duration_ms == 0 {
            return Err(SpriteError::ZeroDuration { index });
        }
    }
    if let SpriteLoop::Range { start, end } = loop_mode
        && (start >= end || end > frames.len())
    {
        return Err(SpriteError::InvalidLoopRange);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_empty_zero_duration_and_invalid_loop_range() {
        assert_eq!(
            SpritePlayer::new(&[], SpriteLoop::Once, SpriteDirection::Forward).unwrap_err(),
            SpriteError::EmptyFrames
        );

        let zero_frames = [SpriteFrame::new(1, 50), SpriteFrame::new(2, 0)];
        assert_eq!(
            SpritePlayer::new(&zero_frames, SpriteLoop::Once, SpriteDirection::Forward)
                .unwrap_err(),
            SpriteError::ZeroDuration { index: 1 }
        );

        let valid = [SpriteFrame::new(1, 50), SpriteFrame::new(2, 50)];
        assert_eq!(
            SpritePlayer::new(
                &valid,
                SpriteLoop::Range { start: 1, end: 1 },
                SpriteDirection::Forward
            )
            .unwrap_err(),
            SpriteError::InvalidLoopRange
        );
        assert_eq!(
            SpritePlayer::new(
                &valid,
                SpriteLoop::Range { start: 0, end: 3 },
                SpriteDirection::Forward
            )
            .unwrap_err(),
            SpriteError::InvalidLoopRange
        );
    }

    #[test]
    fn handles_uneven_durations_and_multi_round_late_frames() {
        let frames = [
            SpriteFrame::new(10, 50),
            SpriteFrame::new(20, 100),
            SpriteFrame::new(30, 150),
        ]; // total = 300ms
        let mut player = SpritePlayer::new(
            &frames,
            SpriteLoop::Range { start: 0, end: 3 },
            SpriteDirection::Forward,
        )
        .unwrap();

        let s0 = player.advance(0);
        assert_eq!((s0.index, s0.frame_id, s0.changed), (0, 10, true));

        let s1 = player.advance(49);
        assert_eq!((s1.index, s1.frame_id, s1.changed), (0, 10, false));

        // Cross into frame 1 (50ms) and frame 2 (150ms) with a single uneven step.
        let s2 = player.advance(110); // elapsed = 159 -> frame 2 at 9ms
        assert_eq!((s2.index, s2.frame_id, s2.changed), (2, 30, true));

        // Late by 10 full rounds (3000ms) + 200ms -> wraps to frame 1 (59ms into frame 1).
        let s3 = player.advance(3200);
        assert_eq!((s3.index, s3.frame_id, s3.changed), (1, 20, true));
    }

    #[test]
    fn stops_at_end_for_once_and_supports_reverse() {
        let frames = [
            SpriteFrame::new(1, 30),
            SpriteFrame::new(2, 40),
            SpriteFrame::new(3, 50),
        ];
        let mut player =
            SpritePlayer::new(&frames, SpriteLoop::Once, SpriteDirection::Forward).unwrap();
        let s = player.advance(500);
        assert_eq!((s.index, s.frame_id, s.finished), (2, 3, true));
        assert!(player.is_finished());

        let mut rev =
            SpritePlayer::new(&frames, SpriteLoop::Once, SpriteDirection::Reverse).unwrap();
        let r0 = rev.advance(0);
        assert_eq!((r0.index, r0.frame_id, r0.finished), (2, 3, false));
        let r1 = rev.advance(50);
        assert_eq!((r1.index, r1.frame_id, r1.finished), (1, 2, false));
        let r2 = rev.advance(500);
        assert_eq!((r2.index, r2.frame_id, r2.finished), (0, 1, true));
    }

    #[test]
    fn suppresses_refresh_when_frame_id_is_unchanged() {
        let frames = [
            SpriteFrame::new(7, 40),
            SpriteFrame::new(7, 40),
            SpriteFrame::new(8, 40),
        ];
        let mut player = SpritePlayer::new(
            &frames,
            SpriteLoop::Range { start: 0, end: 3 },
            SpriteDirection::Forward,
        )
        .unwrap();

        let s0 = player.advance(0);
        assert!(s0.changed);
        assert_eq!(s0.frame_id, 7);

        // Index moves 0 -> 1, but frame_id stays 7 -> no refresh requested.
        let s1 = player.advance(45);
        assert_eq!(s1.index, 1);
        assert_eq!(s1.frame_id, 7);
        assert!(!s1.changed);

        // Index moves 1 -> 2, frame_id changes 7 -> 8 -> refresh requested.
        let s2 = player.advance(45);
        assert_eq!(s2.index, 2);
        assert_eq!(s2.frame_id, 8);
        assert!(s2.changed);
    }

    #[test]
    fn supports_interrupt_and_direction_flip() {
        let seq_a = [SpriteFrame::new(1, 50), SpriteFrame::new(2, 50)];
        let seq_b = [SpriteFrame::new(9, 25), SpriteFrame::new(10, 25)];
        let mut player = SpritePlayer::new(
            &seq_a,
            SpriteLoop::Range { start: 0, end: 2 },
            SpriteDirection::Forward,
        )
        .unwrap();
        assert_eq!(player.advance(0).frame_id, 1);

        player
            .interrupt(&seq_b, SpriteLoop::Once, SpriteDirection::Forward)
            .unwrap();
        let s = player.advance(0);
        assert_eq!((s.frame_id, s.changed, s.finished), (9, true, false));

        player.set_direction(SpriteDirection::Reverse);
        let r = player.advance(30);
        assert_eq!((r.index, r.frame_id, r.finished), (0, 9, true));
    }
}
