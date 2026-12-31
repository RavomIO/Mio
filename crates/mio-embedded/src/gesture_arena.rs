//! Fixed-capacity gesture arena for arbitrating Tap, LongPress, and Drag candidates
//! before the first action commits.
//!
//! Strictly `#![no_std]` and zero-heap. At most one winner is chosen per input sequence;
//! losing or removed candidates receive a cancellation/rejection notice with
//! `clear_visual_feedback = true` so no stale feedback or business side effects remain.

/// Default maximum number of concurrent candidate recognizers in a [`GestureArena`].
pub const MAX_ARENA_MEMBERS: usize = 8;

/// Identifier of a candidate recognizer / widget participating in an arena.
pub type MemberId = u32;

/// High-level gesture role competing in the arena.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum GestureRole {
    Tap,
    LongPress,
    Drag,
}

/// Current lifecycle state of a candidate inside the arena.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum MemberState {
    Active,
    Accepted,
    Rejected,
    Cancelled,
}

/// Disposition delivered to a candidate when its arena outcome is decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ArenaDisposition {
    Accepted,
    Rejected,
    Cancelled,
}

/// Snapshot of a registered candidate inside the arena.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ArenaMember {
    pub id: MemberId,
    pub role: GestureRole,
    pub state: MemberState,
    pub visual_feedback: bool,
}

/// Unified notification emitted when a candidate wins, loses, or is cancelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ArenaNotice {
    pub id: MemberId,
    pub role: GestureRole,
    pub disposition: ArenaDisposition,
    pub clear_visual_feedback: bool,
}

/// Overall resolution status of the current input sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ArenaResolution {
    Pending,
    Winner { id: MemberId, role: GestureRole },
    CancelledAll,
}

/// Error returned when registering or updating a candidate fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ArenaError {
    ArenaFull,
    ArenaClosed,
    DuplicateMember,
    UnknownMember,
}

/// Fixed-capacity batch of [`ArenaNotice`] values produced by a single arena transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoticeBatch<const N: usize = MAX_ARENA_MEMBERS> {
    items: [Option<ArenaNotice>; N],
    len: usize,
}

impl<const N: usize> Default for NoticeBatch<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> NoticeBatch<N> {
    /// Creates an empty batch.
    pub const fn new() -> Self {
        Self {
            items: [None; N],
            len: 0,
        }
    }

    /// Number of notices in the batch.
    #[inline]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` if no notices were emitted.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn push(&mut self, notice: ArenaNotice) {
        if self.len < N {
            self.items[self.len] = Some(notice);
            self.len += 1;
        }
    }

    /// Iterates over emitted notices in order.
    pub fn iter(&self) -> impl Iterator<Item = &ArenaNotice> {
        self.items[..self.len].iter().filter_map(|item| item.as_ref())
    }
}

/// Fixed-capacity gesture arena for a single pointer sequence.
#[derive(Debug, Clone, Copy)]
pub struct GestureArena<const N: usize = MAX_ARENA_MEMBERS> {
    members: [Option<ArenaMember>; N],
    winner: Option<usize>,
    closed: bool,
    cancelled_all: bool,
    pointer_count: u8,
    start_x: i32,
    start_y: i32,
    down_ms: u64,
    drag_slop: i32,
    long_press_ms: u64,
}

impl<const N: usize> GestureArena<N> {
    /// Creates a new arena with the given drag slop (in pixels) and long-press threshold (in ms).
    pub const fn new(drag_slop: i32, long_press_ms: u64) -> Self {
        Self {
            members: [None; N],
            winner: None,
            closed: false,
            cancelled_all: false,
            pointer_count: 0,
            start_x: 0,
            start_y: 0,
            down_ms: 0,
            drag_slop: if drag_slop < 0 { 0 } else { drag_slop },
            long_press_ms,
        }
    }

    /// Resets the arena for the next input sequence.
    pub fn reset(&mut self) {
        self.members = [None; N];
        self.winner = None;
        self.closed = false;
        self.cancelled_all = false;
        self.pointer_count = 0;
        self.start_x = 0;
        self.start_y = 0;
        self.down_ms = 0;
    }

    /// Starts a new single-pointer sequence at `(x, y)` and timestamp `now_ms`.
    pub fn begin(&mut self, x: i32, y: i32, now_ms: u64) {
        self.reset();
        self.pointer_count = 1;
        self.start_x = x;
        self.start_y = y;
        self.down_ms = now_ms;
    }

    /// Registers a candidate recognizer in the open arena.
    pub fn add(&mut self, id: MemberId, role: GestureRole) -> Result<(), ArenaError> {
        if self.closed || self.winner.is_some() || self.cancelled_all {
            return Err(ArenaError::ArenaClosed);
        }
        let mut free_slot = None;
        for (idx, slot) in self.members.iter().enumerate() {
            match slot {
                Some(m) if m.id == id => return Err(ArenaError::DuplicateMember),
                None if free_slot.is_none() => free_slot = Some(idx),
                _ => {}
            }
        }
        let idx = free_slot.ok_or(ArenaError::ArenaFull)?;
        self.members[idx] = Some(ArenaMember {
            id,
            role,
            state: MemberState::Active,
            visual_feedback: true,
        });
        Ok(())
    }

    /// Returns the snapshot of a candidate by `id`, if still present.
    pub fn member(&self, id: MemberId) -> Option<ArenaMember> {
        self.members
            .iter()
            .filter_map(|m| *m)
            .find(|m| m.id == id)
    }

    /// Returns the current winner `(id, role)`, if one has been elected.
    pub fn winner(&self) -> Option<(MemberId, GestureRole)> {
        let idx = self.winner?;
        let m = self.members[idx]?;
        Some((m.id, m.role))
    }

    /// Returns the overall resolution state of the arena.
    pub fn resolution(&self) -> ArenaResolution {
        if let Some((id, role)) = self.winner() {
            ArenaResolution::Winner { id, role }
        } else if self.cancelled_all {
            ArenaResolution::CancelledAll
        } else {
            ArenaResolution::Pending
        }
    }

    /// Candidate `id` explicitly accepts the gesture, winning if no winner exists yet.
    pub fn accept(&mut self, id: MemberId) -> Result<NoticeBatch<N>, ArenaError> {
        let idx = self.find_index(id).ok_or(ArenaError::UnknownMember)?;
        if self.winner.is_some() || self.cancelled_all {
            return Ok(NoticeBatch::new());
        }
        Ok(self.elect_winner(idx))
    }

    /// Candidate `id` explicitly rejects the gesture and clears its visual feedback.
    pub fn reject(&mut self, id: MemberId) -> Result<NoticeBatch<N>, ArenaError> {
        let idx = self.find_index(id).ok_or(ArenaError::UnknownMember)?;
        let mut batch = NoticeBatch::new();
        if let Some(m) = self.members[idx].as_mut()
            && m.state == MemberState::Active
        {
            m.state = MemberState::Rejected;
            m.visual_feedback = false;
            batch.push(ArenaNotice {
                id: m.id,
                role: m.role,
                disposition: ArenaDisposition::Rejected,
                clear_visual_feedback: true,
            });
        }
        if self.winner.is_none() && !self.cancelled_all && self.closed {
            self.try_elect_last_survivor(&mut batch);
        }
        Ok(batch)
    }

    /// Removes a widget/candidate from the arena (e.g. unmounted mid-gesture),
    /// clearing its visual feedback and revoking its win if it was the winner.
    pub fn remove_member(&mut self, id: MemberId) -> Option<ArenaNotice> {
        let idx = self.find_index(id)?;
        let member = self.members[idx].take()?;
        let was_winner = self.winner == Some(idx);
        if was_winner {
            self.winner = None;
            self.cancelled_all = true;
            self.closed = true;
        }
        Some(ArenaNotice {
            id: member.id,
            role: member.role,
            disposition: ArenaDisposition::Cancelled,
            clear_visual_feedback: member.visual_feedback || was_winner,
        })
    }

    /// Handles a pointer movement sample.
    ///
    /// Small jitter within `drag_slop` preserves all candidates. Movement exceeding
    /// `drag_slop` before long-press triggers rejects `Tap` and `LongPress` and elects
    /// the first active `Drag` candidate if one is present.
    pub fn pointer_move(&mut self, x: i32, y: i32, now_ms: u64) -> NoticeBatch<N> {
        let mut batch = NoticeBatch::new();
        if self.winner.is_some() || self.cancelled_all {
            return batch;
        }
        if self.pointer_count != 1 {
            return batch;
        }
        let dx = x.saturating_sub(self.start_x).saturating_abs();
        let dy = y.saturating_sub(self.start_y).saturating_abs();
        if dx <= self.drag_slop && dy <= self.drag_slop {
            return batch;
        }
        // Real movement started before long-press fired (or after): reject Tap & LongPress.
        let _elapsed = now_ms.saturating_sub(self.down_ms);
        for slot in self.members.iter_mut() {
            if let Some(m) = slot.as_mut()
                && m.state == MemberState::Active
                && matches!(m.role, GestureRole::Tap | GestureRole::LongPress)
            {
                m.state = MemberState::Rejected;
                m.visual_feedback = false;
                batch.push(ArenaNotice {
                    id: m.id,
                    role: m.role,
                    disposition: ArenaDisposition::Rejected,
                    clear_visual_feedback: true,
                });
            }
        }
        if let Some(drag_idx) = self.first_active_with_role(GestureRole::Drag) {
            let win_notices = self.elect_winner(drag_idx);
            for notice in win_notices.iter() {
                batch.push(*notice);
            }
        }
        batch
    }

    /// Advances time checks; if `long_press_ms` has elapsed with no winner, elects `LongPress`.
    pub fn tick(&mut self, now_ms: u64) -> NoticeBatch<N> {
        let batch = NoticeBatch::new();
        if self.winner.is_some() || self.cancelled_all || self.pointer_count != 1 {
            return batch;
        }
        if now_ms.saturating_sub(self.down_ms) < self.long_press_ms {
            return batch;
        }
        if let Some(lp_idx) = self.first_active_with_role(GestureRole::LongPress) {
            return self.elect_winner(lp_idx);
        }
        batch
    }

    /// Handles an additional finger joining the gesture.
    ///
    /// Cancels all single-pointer candidates, clears their visual feedback, and closes the arena.
    pub fn pointer_add(&mut self) -> NoticeBatch<N> {
        self.pointer_count = self.pointer_count.saturating_add(1);
        let mut batch = NoticeBatch::new();
        if self.cancelled_all {
            return batch;
        }
        self.winner = None;
        self.cancelled_all = true;
        self.closed = true;
        for slot in self.members.iter_mut() {
            if let Some(m) = slot.as_mut()
                && matches!(m.state, MemberState::Active | MemberState::Accepted)
            {
                m.state = MemberState::Cancelled;
                m.visual_feedback = false;
                batch.push(ArenaNotice {
                    id: m.id,
                    role: m.role,
                    disposition: ArenaDisposition::Cancelled,
                    clear_visual_feedback: true,
                });
            }
        }
        batch
    }

    /// Closes the arena on pointer release; elects `Tap` if released before `long_press_ms`.
    pub fn pointer_up(&mut self, now_ms: u64) -> NoticeBatch<N> {
        self.closed = true;
        if self.pointer_count > 0 {
            self.pointer_count -= 1;
        }
        let mut batch = NoticeBatch::new();
        if self.winner.is_some() || self.cancelled_all {
            return batch;
        }
        if now_ms.saturating_sub(self.down_ms) < self.long_press_ms
            && let Some(tap_idx) = self.first_active_with_role(GestureRole::Tap)
        {
            return self.elect_winner(tap_idx);
        }
        self.try_elect_last_survivor(&mut batch);
        batch
    }

    fn find_index(&self, id: MemberId) -> Option<usize> {
        self.members
            .iter()
            .position(|slot| matches!(slot, Some(m) if m.id == id))
    }

    fn first_active_with_role(&self, role: GestureRole) -> Option<usize> {
        self.members.iter().position(|slot| {
            matches!(slot, Some(m) if m.state == MemberState::Active && m.role == role)
        })
    }

    fn elect_winner(&mut self, win_idx: usize) -> NoticeBatch<N> {
        self.winner = Some(win_idx);
        self.closed = true;
        let mut batch = NoticeBatch::new();
        for (idx, slot) in self.members.iter_mut().enumerate() {
            if let Some(m) = slot.as_mut() {
                if idx == win_idx {
                    m.state = MemberState::Accepted;
                    batch.push(ArenaNotice {
                        id: m.id,
                        role: m.role,
                        disposition: ArenaDisposition::Accepted,
                        clear_visual_feedback: false,
                    });
                } else if matches!(m.state, MemberState::Active | MemberState::Accepted) {
                    m.state = MemberState::Rejected;
                    m.visual_feedback = false;
                    batch.push(ArenaNotice {
                        id: m.id,
                        role: m.role,
                        disposition: ArenaDisposition::Rejected,
                        clear_visual_feedback: true,
                    });
                }
            }
        }
        batch
    }

    fn try_elect_last_survivor(&mut self, batch: &mut NoticeBatch<N>) {
        let mut survivor = None;
        let mut active_count = 0usize;
        for (idx, slot) in self.members.iter().enumerate() {
            if matches!(slot, Some(m) if m.state == MemberState::Active) {
                survivor = Some(idx);
                active_count += 1;
            }
        }
        if active_count == 1
            && let Some(idx) = survivor
        {
            let win_notices = self.elect_winner(idx);
            for notice in win_notices.iter() {
                batch.push(*notice);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup_arena() -> GestureArena {
        let mut arena = GestureArena::new(4, 500);
        arena.begin(10, 20, 1000);
        arena.add(1, GestureRole::Tap).unwrap();
        arena.add(2, GestureRole::LongPress).unwrap();
        arena.add(3, GestureRole::Drag).unwrap();
        arena
    }

    #[test]
    fn move_just_before_long_press_elects_drag_and_clears_losers() {
        let mut arena = setup_arena();
        // Move beyond drag_slop 1ms before long-press threshold (1499 - 1000 = 499 < 500).
        let notices = arena.pointer_move(16, 20, 1499);
        assert_eq!(
            arena.resolution(),
            ArenaResolution::Winner {
                id: 3,
                role: GestureRole::Drag
            }
        );
        // Losers have visual feedback cleared.
        assert!(!arena.member(1).unwrap().visual_feedback);
        assert!(!arena.member(2).unwrap().visual_feedback);
        assert!(arena.member(3).unwrap().visual_feedback);
        // Subsequent tick at threshold must not override winner.
        assert!(arena.tick(1500).is_empty());
        assert_eq!(arena.winner(), Some((3, GestureRole::Drag)));
        // Notices recorded rejection with clear_visual_feedback for Tap and LongPress.
        assert!(notices.iter().any(|n| {
            n.id == 1 && n.disposition == ArenaDisposition::Rejected && n.clear_visual_feedback
        }));
        assert!(notices.iter().any(|n| {
            n.id == 2 && n.disposition == ArenaDisposition::Rejected && n.clear_visual_feedback
        }));
    }

    #[test]
    fn slight_jitter_keeps_candidates_pending_until_long_press() {
        let mut arena = setup_arena();
        // Jitter within slop (+/-4 px) must not eliminate Tap or LongPress.
        assert!(arena.pointer_move(13, 24, 1200).is_empty());
        assert!(arena.pointer_move(7, 17, 1400).is_empty());
        assert_eq!(arena.resolution(), ArenaResolution::Pending);
        assert!(arena.member(1).unwrap().visual_feedback);
        assert!(arena.member(2).unwrap().visual_feedback);
        assert!(arena.member(3).unwrap().visual_feedback);

        // Long-press fires at threshold.
        let notices = arena.tick(1500);
        assert_eq!(
            arena.resolution(),
            ArenaResolution::Winner {
                id: 2,
                role: GestureRole::LongPress
            }
        );
        assert!(!arena.member(1).unwrap().visual_feedback);
        assert!(arena.member(2).unwrap().visual_feedback);
        assert!(!arena.member(3).unwrap().visual_feedback);
        assert!(notices.iter().any(|n| {
            n.id == 1 && n.disposition == ArenaDisposition::Rejected && n.clear_visual_feedback
        }));
        assert!(notices.iter().any(|n| {
            n.id == 3 && n.disposition == ArenaDisposition::Rejected && n.clear_visual_feedback
        }));
    }

    #[test]
    fn second_finger_cancels_all_candidates_and_clears_feedback() {
        let mut arena = setup_arena();
        let notices = arena.pointer_add();
        assert_eq!(arena.resolution(), ArenaResolution::CancelledAll);
        assert_eq!(arena.winner(), None);
        assert_eq!(notices.len(), 3);
        for id in [1, 2, 3] {
            let m = arena.member(id).unwrap();
            assert_eq!(m.state, MemberState::Cancelled);
            assert!(!m.visual_feedback);
        }
        for n in notices.iter() {
            assert_eq!(n.disposition, ArenaDisposition::Cancelled);
            assert!(n.clear_visual_feedback);
        }
        // New candidates cannot join after cancellation.
        assert_eq!(arena.add(4, GestureRole::Tap), Err(ArenaError::ArenaClosed));
    }

    #[test]
    fn removing_widget_mid_gesture_clears_feedback_without_dangling_winner() {
        let mut arena = setup_arena();
        let notice = arena.remove_member(1).unwrap();
        assert_eq!(notice.id, 1);
        assert_eq!(notice.disposition, ArenaDisposition::Cancelled);
        assert!(notice.clear_visual_feedback);
        assert_eq!(arena.member(1), None);

        // LongPress can still win among remaining candidates.
        let _ = arena.tick(1500);
        assert_eq!(arena.winner(), Some((2, GestureRole::LongPress)));

        // Removing the winner cancels the arena and clears its feedback.
        let win_removed = arena.remove_member(2).unwrap();
        assert_eq!(win_removed.id, 2);
        assert_eq!(win_removed.disposition, ArenaDisposition::Cancelled);
        assert!(win_removed.clear_visual_feedback);
        assert_eq!(arena.resolution(), ArenaResolution::CancelledAll);
        assert_eq!(arena.winner(), None);
    }

    #[test]
    fn quick_release_elects_tap_with_single_winner() {
        let mut arena = setup_arena();
        let notices = arena.pointer_up(1120);
        assert_eq!(
            arena.resolution(),
            ArenaResolution::Winner {
                id: 1,
                role: GestureRole::Tap
            }
        );
        let accepted_count = notices
            .iter()
            .filter(|n| n.disposition == ArenaDisposition::Accepted)
            .count();
        assert_eq!(accepted_count, 1);
        assert!(!arena.member(2).unwrap().visual_feedback);
        assert!(!arena.member(3).unwrap().visual_feedback);
    }
}
