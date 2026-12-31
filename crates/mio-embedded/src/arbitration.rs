//! Order-independent semantic input arbitration for a single frame.
//!
//! Merges concurrent key, voice, and gesture actions arriving in the same frame
//! into a deterministic [`ArbiterOutput`] with explicit [`ArbitrationReason`]
//! codes for replay and debugging. Strictly `#![no_std]` and zero-heap.

use crate::pal::{GestureDirection, GestureKind, PalEvent, VoiceIntent};

/// Origin of a semantic action within a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ActionSource {
    /// On-device voice / ASR intent (lowest tie-break priority).
    Voice,
    /// Sensor-agnostic gesture event.
    Gesture,
    /// Physical key, button, or rotary encoder (highest tie-break priority).
    Key,
}

/// Semantic business action normalized from hardware/voice/gesture events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum SemanticAction {
    Confirm,
    Cancel,
    Adjust(i32),
    NavigateNext,
    NavigatePrev,
    Command(u16),
}

/// Replayable explanation for how an arbitration outcome was decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ArbitrationReason {
    /// Single action observed for this channel.
    Single,
    /// Multiple confirm actions in the same frame collapsed to one commit.
    DeduplicatedConfirm,
    /// Cancel and confirm arrived in the same frame; cancel wins deterministically.
    CancelOverridesConfirm,
    /// Multiple adjust deltas in the same frame were summed (saturating).
    AccumulatedAdjust,
    /// Multiple navigation steps were combined net of direction.
    DeduplicatedNavigation,
    /// Multiple commands arrived in the same frame; deterministic priority selected winner.
    CommandConflict,
}

/// Deterministic per-frame arbitration result with replay reasons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ArbiterOutput {
    pub confirm: bool,
    pub cancel: bool,
    pub adjust_delta: i32,
    pub nav_delta: i32,
    pub command: Option<u16>,
    pub confirm_reason: Option<ArbitrationReason>,
    pub cancel_reason: Option<ArbitrationReason>,
    pub adjust_reason: Option<ArbitrationReason>,
    pub nav_reason: Option<ArbitrationReason>,
    pub command_reason: Option<ArbitrationReason>,
    pub events_seen: u32,
    pub dropped_duplicates: u32,
}

/// Zero-allocation, polling-order-independent arbiter for one frame of inputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FrameArbiter {
    confirm_count: u32,
    cancel_count: u32,
    adjust_delta: i32,
    adjust_count: u32,
    nav_delta: i32,
    nav_count: u32,
    command: Option<(ActionSource, u16)>,
    command_conflict: bool,
    events_seen: u32,
}

impl FrameArbiter {
    /// Creates an empty arbiter for a new frame.
    pub const fn new() -> Self {
        Self {
            confirm_count: 0,
            cancel_count: 0,
            adjust_delta: 0,
            adjust_count: 0,
            nav_delta: 0,
            nav_count: 0,
            command: None,
            command_conflict: false,
            events_seen: 0,
        }
    }

    /// Feeds a semantic action from `source`. Resolution does not depend on call order.
    pub fn push(&mut self, source: ActionSource, action: SemanticAction) {
        self.events_seen = self.events_seen.saturating_add(1);
        match action {
            SemanticAction::Confirm => {
                self.confirm_count = self.confirm_count.saturating_add(1);
            }
            SemanticAction::Cancel => {
                self.cancel_count = self.cancel_count.saturating_add(1);
            }
            SemanticAction::Adjust(delta) => {
                if delta != 0 {
                    self.adjust_delta = self.adjust_delta.saturating_add(delta);
                    self.adjust_count = self.adjust_count.saturating_add(1);
                }
            }
            SemanticAction::NavigateNext => {
                self.nav_delta = self.nav_delta.saturating_add(1);
                self.nav_count = self.nav_count.saturating_add(1);
            }
            SemanticAction::NavigatePrev => {
                self.nav_delta = self.nav_delta.saturating_sub(1);
                self.nav_count = self.nav_count.saturating_add(1);
            }
            SemanticAction::Command(id) => match self.command {
                None => {
                    self.command = Some((source, id));
                }
                Some((cur_src, cur_id)) => {
                    if cur_src != source || cur_id != id {
                        self.command_conflict = true;
                    }
                    // Deterministic order-independent tie-break:
                    // higher source priority wins; on same source, smaller ID wins.
                    if source > cur_src || (source == cur_src && id < cur_id) {
                        self.command = Some((source, id));
                    }
                }
            },
        }
    }

    /// Maps a [`PalEvent`] into a semantic action and pushes it if applicable.
    pub fn push_pal_event(&mut self, event: PalEvent) {
        match event {
            PalEvent::Confirm => self.push(ActionSource::Key, SemanticAction::Confirm),
            PalEvent::FocusNext => self.push(ActionSource::Key, SemanticAction::NavigateNext),
            PalEvent::FocusPrev => self.push(ActionSource::Key, SemanticAction::NavigatePrev),
            PalEvent::Adjust(d) => self.push(ActionSource::Key, SemanticAction::Adjust(d)),
            PalEvent::VoiceIntent { intent, .. } => match intent {
                VoiceIntent::Confirm => self.push(ActionSource::Voice, SemanticAction::Confirm),
                VoiceIntent::Cancel => self.push(ActionSource::Voice, SemanticAction::Cancel),
                VoiceIntent::NavigateNext => {
                    self.push(ActionSource::Voice, SemanticAction::NavigateNext)
                }
                VoiceIntent::NavigatePrev => {
                    self.push(ActionSource::Voice, SemanticAction::NavigatePrev)
                }
                VoiceIntent::Adjust(d) => self.push(ActionSource::Voice, SemanticAction::Adjust(d)),
                VoiceIntent::Command(id) => {
                    self.push(ActionSource::Voice, SemanticAction::Command(id))
                }
                VoiceIntent::Wake => {}
            },
            PalEvent::Gesture(kind) => match kind {
                GestureKind::Tap => self.push(ActionSource::Gesture, SemanticAction::Confirm),
                GestureKind::Swipe(GestureDirection::Left) => {
                    self.push(ActionSource::Gesture, SemanticAction::Cancel)
                }
                GestureKind::Swipe(GestureDirection::Down) => {
                    self.push(ActionSource::Gesture, SemanticAction::NavigateNext)
                }
                GestureKind::Swipe(GestureDirection::Up) => {
                    self.push(ActionSource::Gesture, SemanticAction::NavigatePrev)
                }
                GestureKind::Custom(id) => {
                    self.push(ActionSource::Gesture, SemanticAction::Command(id))
                }
                GestureKind::DoubleTap
                | GestureKind::LongPress
                | GestureKind::Shake
                | GestureKind::Swipe(GestureDirection::Right)
                | GestureKind::Tilt(_) => {}
            },
            PalEvent::PointerMove { .. }
            | PalEvent::PointerDown { .. }
            | PalEvent::PointerUp { .. }
            | PalEvent::RedrawRequested
            | PalEvent::Quit
            | PalEvent::AgentContext(_) => {}
        }
    }

    /// Resolves all pushed actions for this frame into a deterministic [`ArbiterOutput`].
    pub const fn resolve(self) -> ArbiterOutput {
        let mut out = ArbiterOutput {
            confirm: false,
            cancel: false,
            adjust_delta: self.adjust_delta,
            nav_delta: self.nav_delta,
            command: None,
            confirm_reason: None,
            cancel_reason: None,
            adjust_reason: None,
            nav_reason: None,
            command_reason: None,
            events_seen: self.events_seen,
            dropped_duplicates: 0,
        };

        if self.cancel_count > 0 {
            out.cancel = true;
            if self.confirm_count > 0 {
                out.cancel_reason = Some(ArbitrationReason::CancelOverridesConfirm);
                out.confirm_reason = Some(ArbitrationReason::CancelOverridesConfirm);
                out.dropped_duplicates = self.confirm_count;
            } else {
                out.cancel_reason = Some(ArbitrationReason::Single);
            }
        } else if self.confirm_count > 0 {
            out.confirm = true;
            if self.confirm_count > 1 {
                out.confirm_reason = Some(ArbitrationReason::DeduplicatedConfirm);
                out.dropped_duplicates = self.confirm_count - 1;
            } else {
                out.confirm_reason = Some(ArbitrationReason::Single);
            }
        }

        if self.adjust_count > 1 {
            out.adjust_reason = Some(ArbitrationReason::AccumulatedAdjust);
        } else if self.adjust_count == 1 {
            out.adjust_reason = Some(ArbitrationReason::Single);
        }

        if self.nav_count > 1 {
            out.nav_reason = Some(ArbitrationReason::DeduplicatedNavigation);
        } else if self.nav_count == 1 {
            out.nav_reason = Some(ArbitrationReason::Single);
        }

        if let Some((_, id)) = self.command {
            out.command = Some(id);
            out.command_reason = if self.command_conflict {
                Some(ArbitrationReason::CommandConflict)
            } else {
                Some(ArbitrationReason::Single)
            };
        }

        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_confirms_commit_once() {
        let mut arb = FrameArbiter::new();
        arb.push(ActionSource::Key, SemanticAction::Confirm);
        arb.push(ActionSource::Voice, SemanticAction::Confirm);
        let out = arb.resolve();
        assert!(out.confirm);
        assert!(!out.cancel);
        assert_eq!(out.confirm_reason, Some(ArbitrationReason::DeduplicatedConfirm));
        assert_eq!(out.dropped_duplicates, 1);
    }

    #[test]
    fn cancel_overrides_confirm_regardless_of_order() {
        let mut a = FrameArbiter::new();
        a.push(ActionSource::Key, SemanticAction::Confirm);
        a.push(ActionSource::Voice, SemanticAction::Cancel);

        let mut b = FrameArbiter::new();
        b.push(ActionSource::Voice, SemanticAction::Cancel);
        b.push(ActionSource::Key, SemanticAction::Confirm);

        assert_eq!(a.resolve(), b.resolve());
        let out = a.resolve();
        assert!(!out.confirm);
        assert!(out.cancel);
        assert_eq!(
            out.cancel_reason,
            Some(ArbitrationReason::CancelOverridesConfirm)
        );
        assert_eq!(
            out.confirm_reason,
            Some(ArbitrationReason::CancelOverridesConfirm)
        );
    }

    #[test]
    fn rotary_adjust_steps_accumulate() {
        let mut arb = FrameArbiter::new();
        arb.push(ActionSource::Key, SemanticAction::Adjust(2));
        arb.push(ActionSource::Key, SemanticAction::Adjust(3));
        arb.push(ActionSource::Voice, SemanticAction::Adjust(-1));
        let out = arb.resolve();
        assert_eq!(out.adjust_delta, 4);
        assert_eq!(out.adjust_reason, Some(ArbitrationReason::AccumulatedAdjust));
    }

    #[test]
    fn command_conflict_is_order_independent() {
        let mut a = FrameArbiter::new();
        a.push(ActionSource::Voice, SemanticAction::Command(1));
        a.push(ActionSource::Key, SemanticAction::Command(9));

        let mut b = FrameArbiter::new();
        b.push(ActionSource::Key, SemanticAction::Command(9));
        b.push(ActionSource::Voice, SemanticAction::Command(1));

        assert_eq!(a.resolve(), b.resolve());
        let out = a.resolve();
        assert_eq!(out.command, Some(9));
        assert_eq!(out.command_reason, Some(ArbitrationReason::CommandConflict));
    }

    #[test]
    fn pal_event_adapter_handles_voice_and_gesture() {
        let mut arb = FrameArbiter::new();
        arb.push_pal_event(PalEvent::Confirm);
        arb.push_pal_event(PalEvent::VoiceIntent {
            intent: VoiceIntent::Confirm,
            confidence: 95,
        });
        arb.push_pal_event(PalEvent::Adjust(5));
        arb.push_pal_event(PalEvent::Gesture(GestureKind::Tap));
        let out = arb.resolve();
        assert!(out.confirm);
        assert_eq!(out.dropped_duplicates, 2);
        assert_eq!(out.adjust_delta, 5);
        assert_eq!(out.confirm_reason, Some(ArbitrationReason::DeduplicatedConfirm));
        assert_eq!(out.adjust_reason, Some(ArbitrationReason::Single));
    }
}
