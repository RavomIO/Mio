//! Fixed-capacity, direction-restricted 2D tile adjacency table for swipeable pages.
//!
//! Inspired by LVGL's Tileview widget: each tile declares its four-way neighbors and
//! which swipe directions are allowed. Transitions reuse [`crate::motion::WipeDirection`],
//! and the active/focused tile is only committed once a gesture completes.

use crate::motion::WipeDirection;

/// Compact page identifier stored in the fixed-capacity tile table.
pub type TileId = u16;

/// Cardinal swipe/navigation direction between adjacent tiles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum TileDir {
    Left,
    Right,
    Up,
    Down,
}

impl TileDir {
    /// Returns the bitmask bit for this direction.
    #[inline]
    pub const fn bit(self) -> u8 {
        match self {
            Self::Left => 1 << 0,
            Self::Right => 1 << 1,
            Self::Up => 1 << 2,
            Self::Down => 1 << 3,
        }
    }

    /// Returns the opposite cardinal direction.
    #[inline]
    pub const fn opposite(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Right => Self::Left,
            Self::Up => Self::Down,
            Self::Down => Self::Up,
        }
    }

    /// Maps a tile navigation direction to the corresponding transition wipe direction.
    #[inline]
    pub const fn to_wipe_direction(self) -> WipeDirection {
        match self {
            Self::Left => WipeDirection::RightToLeft,
            Self::Right => WipeDirection::LeftToRight,
            Self::Up => WipeDirection::BottomToTop,
            Self::Down => WipeDirection::TopToBottom,
        }
    }

    /// Resolves a pointer drag delta into a cardinal swipe direction.
    ///
    /// Returns `None` if the dominant axis does not reach `threshold`, or if the
    /// gesture is ambiguous/diagonal (neither axis exceeds the other by at least 1.5x).
    #[inline]
    pub const fn from_delta(dx: i32, dy: i32, threshold: i32) -> Option<Self> {
        let ax = dx.unsigned_abs();
        let ay = dy.unsigned_abs();
        let min_dist = if threshold <= 0 { 1 } else { threshold as u32 };

        if ax < min_dist && ay < min_dist {
            return None;
        }
        // Reject diagonal gestures unless the dominant axis is at least 1.5x the minor axis.
        if ax.saturating_mul(2) < ay.saturating_mul(3)
            && ay.saturating_mul(2) < ax.saturating_mul(3)
        {
            return None;
        }
        if ax > ay {
            if dx > 0 {
                Some(Self::Right)
            } else {
                Some(Self::Left)
            }
        } else if dy > 0 {
            Some(Self::Down)
        } else {
            Some(Self::Up)
        }
    }
}

/// Bitmask of directions from which a tile may be exited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct TileAllowedDirs(u8);

impl TileAllowedDirs {
    pub const NONE: Self = Self(0);
    pub const LEFT: Self = Self(TileDir::Left.bit());
    pub const RIGHT: Self = Self(TileDir::Right.bit());
    pub const UP: Self = Self(TileDir::Up.bit());
    pub const DOWN: Self = Self(TileDir::Down.bit());
    pub const HORIZONTAL: Self = Self(TileDir::Left.bit() | TileDir::Right.bit());
    pub const VERTICAL: Self = Self(TileDir::Up.bit() | TileDir::Down.bit());
    pub const ALL: Self = Self(0b1111);

    /// Returns `true` if `dir` is permitted.
    #[inline]
    pub const fn contains(self, dir: TileDir) -> bool {
        (self.0 & dir.bit()) != 0
    }

    /// Returns a copy with `dir` enabled.
    #[inline]
    pub const fn allow(self, dir: TileDir) -> Self {
        Self(self.0 | dir.bit())
    }

    /// Returns a copy with `dir` disabled.
    #[inline]
    pub const fn forbid(self, dir: TileDir) -> Self {
        Self(self.0 & !dir.bit())
    }
}

impl Default for TileAllowedDirs {
    fn default() -> Self {
        Self::ALL
    }
}

/// Four-way adjacency entry and exit-direction mask for a single tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct TileNeighbors {
    pub left: Option<TileId>,
    pub right: Option<TileId>,
    pub up: Option<TileId>,
    pub down: Option<TileId>,
    pub allowed: TileAllowedDirs,
}

impl TileNeighbors {
    /// Creates an empty neighbor entry with all directions allowed.
    #[inline]
    pub const fn new() -> Self {
        Self {
            left: None,
            right: None,
            up: None,
            down: None,
            allowed: TileAllowedDirs::ALL,
        }
    }

    /// Sets the neighbor for `dir`.
    #[inline]
    pub const fn with_neighbor(mut self, dir: TileDir, id: TileId) -> Self {
        match dir {
            TileDir::Left => self.left = Some(id),
            TileDir::Right => self.right = Some(id),
            TileDir::Up => self.up = Some(id),
            TileDir::Down => self.down = Some(id),
        }
        self
    }

    /// Replaces the allowed exit-direction mask.
    #[inline]
    pub const fn with_allowed(mut self, allowed: TileAllowedDirs) -> Self {
        self.allowed = allowed;
        self
    }

    /// Disables exiting in `dir`.
    #[inline]
    pub const fn forbid(mut self, dir: TileDir) -> Self {
        self.allowed = self.allowed.forbid(dir);
        self
    }

    /// Returns the neighbor in `dir` only if that direction is allowed.
    #[inline]
    pub const fn get(&self, dir: TileDir) -> Option<TileId> {
        if !self.allowed.contains(dir) {
            return None;
        }
        match dir {
            TileDir::Left => self.left,
            TileDir::Right => self.right,
            TileDir::Up => self.up,
            TileDir::Down => self.down,
        }
    }
}

/// Errors returned when mutating a [`TileView`] table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum TileError {
    /// The fixed-capacity adjacency table has no free slot.
    TableFull,
}

/// In-flight swipe transition waiting to be committed or cancelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileTransition {
    pub from: TileId,
    pub to: TileId,
    pub dir: TileDir,
    pub wipe: WipeDirection,
    /// Q16 progress in `[0, 65535]`.
    pub progress_q16: u16,
}

/// Fixed-capacity 2D tile adjacency controller.
///
/// The committed visible page (`active`) and focus page (`focus`) only advance when
/// [`Self::commit`] is called. Invalid, missing, forbidden, or diagonal gestures do
/// not start a transition and do not invoke the page builder callback.
pub struct TileView<const N: usize> {
    entries: [Option<(TileId, TileNeighbors)>; N],
    active: TileId,
    focus: TileId,
    pending: Option<TileTransition>,
}

impl<const N: usize> TileView<N> {
    /// Creates a new tile view starting on `initial`.
    #[inline]
    pub const fn new(initial: TileId) -> Self {
        Self {
            entries: [None; N],
            active: initial,
            focus: initial,
            pending: None,
        }
    }

    /// Inserts or updates the adjacency entry for `id`.
    pub fn set_tile(&mut self, id: TileId, neighbors: TileNeighbors) -> Result<(), TileError> {
        for slot in &mut self.entries {
            if let Some((existing_id, existing_neighbors)) = slot
                && *existing_id == id
            {
                *existing_neighbors = neighbors;
                return Ok(());
            }
        }
        for slot in &mut self.entries {
            if slot.is_none() {
                *slot = Some((id, neighbors));
                return Ok(());
            }
        }
        Err(TileError::TableFull)
    }

    /// Returns whether `id` is registered in the table.
    pub fn contains(&self, id: TileId) -> bool {
        self.entries
            .iter()
            .any(|slot| matches!(slot, Some((eid, _)) if *eid == id))
    }

    /// Looks up the allowed, existing neighbor of `id` in `dir`.
    pub fn neighbor(&self, id: TileId, dir: TileDir) -> Option<TileId> {
        let entry = self
            .entries
            .iter()
            .find_map(|slot| match slot {
                Some((eid, n)) if *eid == id => Some(*n),
                _ => None,
            })?;
        let target = entry.get(dir)?;
        self.contains(target).then_some(target)
    }

    /// Returns the currently committed visible tile.
    #[inline]
    pub const fn active(&self) -> TileId {
        self.active
    }

    /// Returns the currently focused tile.
    #[inline]
    pub const fn focus(&self) -> TileId {
        self.focus
    }

    /// Returns the in-flight transition, if any.
    #[inline]
    pub const fn pending(&self) -> Option<&TileTransition> {
        self.pending.as_ref()
    }

    /// Attempts to begin a swipe transition in `dir` from the active tile.
    ///
    /// Returns `None` without modifying state if a transition is already pending,
    /// the direction is forbidden, or the neighbor is missing/unregistered.
    #[inline]
    pub fn begin_swipe(&mut self, dir: TileDir) -> Option<TileId> {
        self.begin_swipe_with(dir, |_| {})
    }

    /// Attempts to begin a swipe transition in `dir`, invoking `build_page(target)`
    /// only when the edge is valid and allowed.
    pub fn begin_swipe_with<F>(&mut self, dir: TileDir, build_page: F) -> Option<TileId>
    where
        F: FnOnce(TileId),
    {
        if self.pending.is_some() {
            return None;
        }
        let target = self.neighbor(self.active, dir)?;
        build_page(target);
        self.pending = Some(TileTransition {
            from: self.active,
            to: target,
            dir,
            wipe: dir.to_wipe_direction(),
            progress_q16: 0,
        });
        Some(target)
    }

    /// Resolves a drag delta into a cardinal swipe and starts a transition if valid.
    pub fn begin_drag_with<F>(
        &mut self,
        dx: i32,
        dy: i32,
        threshold: i32,
        build_page: F,
    ) -> Option<TileId>
    where
        F: FnOnce(TileId),
    {
        let dir = TileDir::from_delta(dx, dy, threshold)?;
        self.begin_swipe_with(dir, build_page)
    }

    /// Updates the progress (in `[0, 65535]`) of the in-flight transition.
    #[inline]
    pub fn set_progress_q16(&mut self, progress_q16: u16) {
        if let Some(t) = &mut self.pending {
            t.progress_q16 = progress_q16;
        }
    }

    /// Commits the in-flight transition, updating both `active` and `focus`.
    pub fn commit(&mut self) -> Option<TileId> {
        let transition = self.pending.take()?;
        self.active = transition.to;
        self.focus = transition.to;
        Some(transition.to)
    }

    /// Cancels the in-flight transition, keeping `focus` aligned with `active`.
    pub fn cancel(&mut self) {
        self.pending = None;
        self.focus = self.active;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: TileId = 0;
    const DASHBOARD: TileId = 1;
    const SETTINGS: TileId = 2;
    const DETAIL: TileId = 3;

    fn sample_view() -> TileView<4> {
        let mut tv = TileView::new(HOME);
        // HOME -> RIGHT: DASHBOARD, DOWN: SETTINGS (LEFT/UP missing)
        tv.set_tile(
            HOME,
            TileNeighbors::new()
                .with_neighbor(TileDir::Right, DASHBOARD)
                .with_neighbor(TileDir::Down, SETTINGS),
        )
        .unwrap();
        // One-way edge: DASHBOARD cannot swipe LEFT back to HOME.
        tv.set_tile(
            DASHBOARD,
            TileNeighbors::new()
                .with_neighbor(TileDir::Left, HOME)
                .forbid(TileDir::Left)
                .with_neighbor(TileDir::Down, DETAIL),
        )
        .unwrap();
        tv.set_tile(
            SETTINGS,
            TileNeighbors::new().with_neighbor(TileDir::Up, HOME),
        )
        .unwrap();
        tv.set_tile(
            DETAIL,
            TileNeighbors::new().with_neighbor(TileDir::Up, DASHBOARD),
        )
        .unwrap();
        tv
    }

    #[test]
    fn missing_neighbor_and_unregistered_target_do_not_build() {
        let mut tv: TileView<2> = TileView::new(HOME);
        tv.set_tile(
            HOME,
            TileNeighbors::new().with_neighbor(TileDir::Right, 99),
        )
        .unwrap();

        let mut built = 0usize;
        assert_eq!(tv.begin_swipe_with(TileDir::Left, |_| built += 1), None);
        assert_eq!(tv.begin_swipe_with(TileDir::Right, |_| built += 1), None);
        assert_eq!(built, 0);
        assert_eq!(tv.active(), HOME);
        assert_eq!(tv.focus(), HOME);
    }

    #[test]
    fn one_way_edge_blocks_return_and_never_builds() {
        let mut tv = sample_view();
        let mut built = 0usize;

        assert_eq!(
            tv.begin_swipe_with(TileDir::Right, |_| built += 1),
            Some(DASHBOARD)
        );
        assert_eq!(built, 1);
        assert_eq!(tv.pending().unwrap().wipe, WipeDirection::LeftToRight);
        // Active and focus stay on HOME until commit.
        assert_eq!(tv.active(), HOME);
        assert_eq!(tv.focus(), HOME);

        assert_eq!(tv.commit(), Some(DASHBOARD));
        assert_eq!(tv.active(), DASHBOARD);
        assert_eq!(tv.focus(), DASHBOARD);

        // Return edge is forbidden.
        assert_eq!(tv.begin_swipe_with(TileDir::Left, |_| built += 1), None);
        assert_eq!(built, 1);
        assert_eq!(tv.active(), DASHBOARD);
        assert_eq!(tv.focus(), DASHBOARD);
    }

    #[test]
    fn diagonal_swipe_is_rejected() {
        let mut tv = sample_view();
        let mut built = 0usize;

        assert_eq!(tv.begin_drag_with(20, 20, 10, |_| built += 1), None);
        assert_eq!(tv.begin_drag_with(20, 18, 10, |_| built += 1), None);
        assert_eq!(tv.begin_drag_with(5, 2, 10, |_| built += 1), None);
        assert_eq!(built, 0);

        // Clear horizontal swipe succeeds.
        assert_eq!(
            tv.begin_drag_with(30, 5, 10, |_| built += 1),
            Some(DASHBOARD)
        );
        assert_eq!(built, 1);
    }

    #[test]
    fn cancel_restores_focus_and_active() {
        let mut tv = sample_view();
        assert_eq!(tv.begin_swipe(TileDir::Down), Some(SETTINGS));
        tv.set_progress_q16(32_768);
        assert_eq!(tv.pending().unwrap().progress_q16, 32_768);

        tv.cancel();
        assert!(tv.pending().is_none());
        assert_eq!(tv.active(), HOME);
        assert_eq!(tv.focus(), HOME);
    }

    #[test]
    fn repeated_rapid_switch_ignores_overlapping_gesture() {
        let mut tv = sample_view();
        let mut built = 0usize;

        assert_eq!(
            tv.begin_swipe_with(TileDir::Right, |_| built += 1),
            Some(DASHBOARD)
        );
        // Second swipe while transition is in-flight is ignored.
        assert_eq!(tv.begin_swipe_with(TileDir::Down, |_| built += 1), None);
        assert_eq!(built, 1);

        assert_eq!(tv.commit(), Some(DASHBOARD));
        assert_eq!(tv.active(), DASHBOARD);
        assert_eq!(tv.focus(), DASHBOARD);

        // After commit, next swipe proceeds cleanly.
        assert_eq!(
            tv.begin_swipe_with(TileDir::Down, |_| built += 1),
            Some(DETAIL)
        );
        assert_eq!(tv.commit(), Some(DETAIL));
        assert_eq!(tv.active(), DETAIL);
        assert_eq!(tv.focus(), DETAIL);
        assert_eq!(built, 2);
    }

    #[test]
    fn table_full_error() {
        let mut tv: TileView<1> = TileView::new(HOME);
        assert_eq!(tv.set_tile(HOME, TileNeighbors::new()), Ok(()));
        assert_eq!(
            tv.set_tile(DASHBOARD, TileNeighbors::new()),
            Err(TileError::TableFull)
        );
    }
}
