//! Static animation state machine (FSM) for widget feedback transitions.
//!
//! Inspired by Godot's `AnimationNodeStateMachine`: allowed transitions are
//! described as a compact static edge table so the host can verify reachability
//! and zero-duration cycles at zero runtime heap cost. Each accepted transition
//! bumps a monotonic `generation` counter so stale animation-complete callbacks
//! cannot revert a newer state.

use core::mem::size_of_val;

/// Discrete visual states for a controllable widget (e.g. submit button).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum WidgetAnimState {
    Idle = 0,
    Pressed = 1,
    Submitting = 2,
    Success = 3,
    Failed = 4,
}

impl WidgetAnimState {
    /// Total number of states in [`WidgetAnimState`].
    pub const COUNT: usize = 5;

    /// All defined states in canonical order.
    pub const ALL: [Self; Self::COUNT] = [
        Self::Idle,
        Self::Pressed,
        Self::Submitting,
        Self::Success,
        Self::Failed,
    ];

    /// Bit mask representing this state in a `u8` set.
    #[inline]
    pub const fn bit(self) -> u8 {
        1u8 << (self as u8)
    }
}

/// Events that drive transitions between [`WidgetAnimState`] nodes.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum WidgetAnimEvent {
    Press,
    Release,
    Submit,
    Cancel,
    AckOk,
    AckErr,
    Retry,
    Reset,
    AnimDone,
}

/// A single directed edge in the static animation transition graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct AnimEdge {
    pub from: WidgetAnimState,
    pub event: WidgetAnimEvent,
    pub to: WidgetAnimState,
    /// Edge transition timeline duration in milliseconds (`0` = instant).
    pub duration_ms: u16,
}

impl AnimEdge {
    /// Creates a new static transition edge.
    #[inline]
    pub const fn new(
        from: WidgetAnimState,
        event: WidgetAnimEvent,
        to: WidgetAnimState,
        duration_ms: u16,
    ) -> Self {
        Self {
            from,
            event,
            to,
            duration_ms,
        }
    }
}

/// Default static transition table for widget feedback:
/// `Idle` -> `Pressed` -> `Submitting` -> `Success` / `Failed`.
pub const CONTROL_ANIM_EDGES: &[AnimEdge] = &[
    AnimEdge::new(WidgetAnimState::Idle, WidgetAnimEvent::Press, WidgetAnimState::Pressed, 80),
    AnimEdge::new(WidgetAnimState::Pressed, WidgetAnimEvent::Release, WidgetAnimState::Idle, 100),
    AnimEdge::new(
        WidgetAnimState::Pressed,
        WidgetAnimEvent::Submit,
        WidgetAnimState::Submitting,
        120,
    ),
    AnimEdge::new(
        WidgetAnimState::Idle,
        WidgetAnimEvent::Submit,
        WidgetAnimState::Submitting,
        120,
    ),
    AnimEdge::new(
        WidgetAnimState::Submitting,
        WidgetAnimEvent::Cancel,
        WidgetAnimState::Idle,
        120,
    ),
    AnimEdge::new(
        WidgetAnimState::Submitting,
        WidgetAnimEvent::AckOk,
        WidgetAnimState::Success,
        180,
    ),
    AnimEdge::new(
        WidgetAnimState::Submitting,
        WidgetAnimEvent::AckErr,
        WidgetAnimState::Failed,
        180,
    ),
    AnimEdge::new(
        WidgetAnimState::Failed,
        WidgetAnimEvent::Retry,
        WidgetAnimState::Submitting,
        120,
    ),
    AnimEdge::new(WidgetAnimState::Failed, WidgetAnimEvent::Reset, WidgetAnimState::Idle, 100),
    AnimEdge::new(
        WidgetAnimState::Success,
        WidgetAnimEvent::AnimDone,
        WidgetAnimState::Idle,
        120,
    ),
    AnimEdge::new(WidgetAnimState::Success, WidgetAnimEvent::Reset, WidgetAnimState::Idle, 100),
];

/// Static verification report for an [`AnimEdge`] transition graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct GraphReport {
    /// Number of states in [`WidgetAnimState`].
    pub node_count: usize,
    /// Number of edges in the checked graph.
    pub edge_count: usize,
    /// Total static byte size of the edge slice (`size_of::<AnimEdge>() * edge_count`).
    pub edge_bytes: usize,
    /// Bitmask of states unreachable from the start state (`0` = all reachable).
    pub unreachable_mask: u8,
    /// `true` if a cycle composed solely of `duration_ms == 0` edges exists.
    pub has_zero_duration_cycle: bool,
}

impl GraphReport {
    /// Returns `true` when all states are reachable and no zero-duration cycle exists.
    #[inline]
    pub const fn is_valid(&self) -> bool {
        self.unreachable_mask == 0 && !self.has_zero_duration_cycle
    }
}

/// Checks reachability from `start` and detects zero-duration cycles without heap allocation.
pub const fn check_graph(edges: &[AnimEdge], start: WidgetAnimState) -> GraphReport {
    let all_mask: u8 = (1u8 << WidgetAnimState::COUNT) - 1;
    let mut reachable = start.bit();

    // Fixed-point reachability (at most COUNT iterations needed).
    let mut iter = 0;
    while iter < WidgetAnimState::COUNT {
        let mut changed = false;
        let mut i = 0;
        while i < edges.len() {
            let e = edges[i];
            if (reachable & e.from.bit()) != 0 && (reachable & e.to.bit()) == 0 {
                reachable |= e.to.bit();
                changed = true;
            }
            i += 1;
        }
        if !changed {
            break;
        }
        iter += 1;
    }

    // Zero-duration cycle detection via transitive closure matrix over u8 bitmasks.
    // `zero_reach[s]` holds the bitmask of states reachable from `s` in >= 1 zero-duration steps.
    let mut zero_reach = [0u8; WidgetAnimState::COUNT];
    let mut i = 0;
    while i < edges.len() {
        let e = edges[i];
        if e.duration_ms == 0 {
            zero_reach[e.from as usize] |= e.to.bit();
        }
        i += 1;
    }

    let mut k = 0;
    while k < WidgetAnimState::COUNT {
        let mut s = 0;
        while s < WidgetAnimState::COUNT {
            if (zero_reach[s] & (1u8 << k)) != 0 {
                zero_reach[s] |= zero_reach[k];
            }
            s += 1;
        }
        k += 1;
    }

    let mut has_zero_duration_cycle = false;
    let mut s = 0;
    while s < WidgetAnimState::COUNT {
        if (zero_reach[s] & (1u8 << s)) != 0 {
            has_zero_duration_cycle = true;
            break;
        }
        s += 1;
    }

    GraphReport {
        node_count: WidgetAnimState::COUNT,
        edge_count: edges.len(),
        edge_bytes: size_of_val(edges),
        unreachable_mask: all_mask & !reachable,
        has_zero_duration_cycle,
    }
}

/// Information returned when an [`AnimFsm`] accepts a transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct AnimTransition {
    pub from: WidgetAnimState,
    pub to: WidgetAnimState,
    pub duration_ms: u16,
    /// Monotonic generation token associated with the newly entered state.
    pub generation: u32,
}

/// Error returned when an event has no authorized edge from the current state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct TransitionError {
    pub from: WidgetAnimState,
    pub event: WidgetAnimEvent,
}

/// Error returned by [`AnimFsm::on_anim_done`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum StaleAnimError {
    /// The completion callback belonged to an older transition generation.
    StaleGeneration { expected: u32, got: u32 },
    /// No `AnimDone` edge exists from the current state.
    Unauthorized(TransitionError),
}

/// Zero-heap runtime state machine backed by a static slice of [`AnimEdge`].
#[derive(Debug, Clone, Copy)]
pub struct AnimFsm<'a> {
    edges: &'a [AnimEdge],
    state: WidgetAnimState,
    generation: u32,
    active_duration_ms: u16,
}

impl<'a> AnimFsm<'a> {
    /// Creates a new FSM starting in `initial` using the provided static edge table.
    #[inline]
    pub const fn new(edges: &'a [AnimEdge], initial: WidgetAnimState) -> Self {
        Self {
            edges,
            state: initial,
            generation: 0,
            active_duration_ms: 0,
        }
    }

    /// Current visual state.
    #[inline]
    pub const fn state(&self) -> WidgetAnimState {
        self.state
    }

    /// Current monotonic transition generation.
    #[inline]
    pub const fn generation(&self) -> u32 {
        self.generation
    }

    /// Duration in milliseconds of the most recently accepted transition edge.
    #[inline]
    pub const fn active_duration_ms(&self) -> u16 {
        self.active_duration_ms
    }

    /// Static byte size of the backing edge table.
    #[inline]
    pub const fn table_bytes(&self) -> usize {
        size_of_val(self.edges)
    }

    /// Runs [`check_graph`] on the backing edge table.
    #[inline]
    pub const fn report(&self, start: WidgetAnimState) -> GraphReport {
        check_graph(self.edges, start)
    }

    /// Attempts to transition on `event`. Unauthorized transitions are rejected without mutation.
    pub fn dispatch(&mut self, event: WidgetAnimEvent) -> Result<AnimTransition, TransitionError> {
        let from = self.state;
        for edge in self.edges {
            if edge.from == from && edge.event == event {
                self.state = edge.to;
                self.generation = self.generation.wrapping_add(1);
                self.active_duration_ms = edge.duration_ms;
                return Ok(AnimTransition {
                    from,
                    to: edge.to,
                    duration_ms: edge.duration_ms,
                    generation: self.generation,
                });
            }
        }
        Err(TransitionError { from, event })
    }

    /// Handles an animation-completion callback tagged with `generation`.
    /// Stale callbacks from earlier transitions are ignored so they cannot revert newer state.
    pub fn on_anim_done(&mut self, generation: u32) -> Result<AnimTransition, StaleAnimError> {
        if generation != self.generation {
            return Err(StaleAnimError::StaleGeneration {
                expected: self.generation,
                got: generation,
            });
        }
        self.dispatch(WidgetAnimEvent::AnimDone)
            .map_err(StaleAnimError::Unauthorized)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_control_graph_is_valid_and_reports_bytes() {
        let report = check_graph(CONTROL_ANIM_EDGES, WidgetAnimState::Idle);
        assert!(report.is_valid());
        assert_eq!(report.node_count, WidgetAnimState::COUNT);
        assert_eq!(report.edge_count, CONTROL_ANIM_EDGES.len());
        assert_eq!(report.edge_bytes, size_of_val(CONTROL_ANIM_EDGES));
        assert!(report.edge_bytes > 0);
        assert_eq!(report.unreachable_mask, 0);
        assert!(!report.has_zero_duration_cycle);
    }

    #[test]
    fn detects_unreachable_state_and_zero_duration_cycle() {
        const BAD_EDGES: &[AnimEdge] = &[
            AnimEdge::new(WidgetAnimState::Idle, WidgetAnimEvent::Press, WidgetAnimState::Pressed, 0),
            AnimEdge::new(WidgetAnimState::Pressed, WidgetAnimEvent::Release, WidgetAnimState::Idle, 0),
        ];
        let report = check_graph(BAD_EDGES, WidgetAnimState::Idle);
        assert!(!report.is_valid());
        assert!(report.has_zero_duration_cycle);
        assert_ne!(report.unreachable_mask & WidgetAnimState::Submitting.bit(), 0);
        assert_ne!(report.unreachable_mask & WidgetAnimState::Success.bit(), 0);
        assert_ne!(report.unreachable_mask & WidgetAnimState::Failed.bit(), 0);
    }

    #[test]
    fn cancel_during_submit() {
        let mut fsm = AnimFsm::new(CONTROL_ANIM_EDGES, WidgetAnimState::Idle);
        let t1 = fsm.dispatch(WidgetAnimEvent::Press).unwrap();
        assert_eq!(t1.to, WidgetAnimState::Pressed);
        let t2 = fsm.dispatch(WidgetAnimEvent::Submit).unwrap();
        assert_eq!(t2.to, WidgetAnimState::Submitting);
        let t3 = fsm.dispatch(WidgetAnimEvent::Cancel).unwrap();
        assert_eq!(t3.to, WidgetAnimState::Idle);
        assert_eq!(fsm.state(), WidgetAnimState::Idle);
    }

    #[test]
    fn retry_after_failure_then_success() {
        let mut fsm = AnimFsm::new(CONTROL_ANIM_EDGES, WidgetAnimState::Idle);
        fsm.dispatch(WidgetAnimEvent::Submit).unwrap();
        fsm.dispatch(WidgetAnimEvent::AckErr).unwrap();
        assert_eq!(fsm.state(), WidgetAnimState::Failed);

        let retry = fsm.dispatch(WidgetAnimEvent::Retry).unwrap();
        assert_eq!(retry.to, WidgetAnimState::Submitting);

        let ok = fsm.dispatch(WidgetAnimEvent::AckOk).unwrap();
        assert_eq!(ok.to, WidgetAnimState::Success);
        let done = fsm.on_anim_done(ok.generation).unwrap();
        assert_eq!(done.to, WidgetAnimState::Idle);
    }

    #[test]
    fn duplicate_ack_and_unauthorized_transitions_are_rejected() {
        let mut fsm = AnimFsm::new(CONTROL_ANIM_EDGES, WidgetAnimState::Idle);
        // Cannot AckOk from Idle.
        assert_eq!(
            fsm.dispatch(WidgetAnimEvent::AckOk),
            Err(TransitionError {
                from: WidgetAnimState::Idle,
                event: WidgetAnimEvent::AckOk,
            })
        );
        fsm.dispatch(WidgetAnimEvent::Submit).unwrap();
        let ok = fsm.dispatch(WidgetAnimEvent::AckOk).unwrap();
        assert_eq!(fsm.state(), WidgetAnimState::Success);

        // Duplicate receipt (AckOk or AckErr) must be rejected.
        assert_eq!(
            fsm.dispatch(WidgetAnimEvent::AckOk),
            Err(TransitionError {
                from: WidgetAnimState::Success,
                event: WidgetAnimEvent::AckOk,
            })
        );
        assert_eq!(
            fsm.dispatch(WidgetAnimEvent::AckErr),
            Err(TransitionError {
                from: WidgetAnimState::Success,
                event: WidgetAnimEvent::AckErr,
            })
        );
        assert_eq!(fsm.state(), WidgetAnimState::Success);
        assert_eq!(fsm.generation(), ok.generation);
    }

    #[test]
    fn stale_anim_done_cannot_revert_new_state() {
        let mut fsm = AnimFsm::new(CONTROL_ANIM_EDGES, WidgetAnimState::Idle);
        let submit = fsm.dispatch(WidgetAnimEvent::Submit).unwrap();
        let ok = fsm.dispatch(WidgetAnimEvent::AckOk).unwrap();
        // Reset immediately to Idle before the Success animation finishes.
        let reset = fsm.dispatch(WidgetAnimEvent::Reset).unwrap();
        assert_eq!(fsm.state(), WidgetAnimState::Idle);

        // Stale completion from `ok.generation` or `submit.generation` is rejected.
        assert_eq!(
            fsm.on_anim_done(ok.generation),
            Err(StaleAnimError::StaleGeneration {
                expected: reset.generation,
                got: ok.generation,
            })
        );
        assert_eq!(
            fsm.on_anim_done(submit.generation),
            Err(StaleAnimError::StaleGeneration {
                expected: reset.generation,
                got: submit.generation,
            })
        );
        assert_eq!(fsm.state(), WidgetAnimState::Idle);
    }
}
