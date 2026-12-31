//! Bounded, zero-heap read/write conflict checker for optional asynchronous draw backends.
//!
//! Inspired by LVGL's draw pipeline, each pending draw task declares its source-read and
//! destination-write footprints. A pending task may overtake a busy (`Running`) task only
//! when it has no WAW/RAW/WAR conflict with any running task or any earlier pending task.
//! Tasks with [`AccessRange::Unknown`] act as full scheduling barriers.

use crate::IRect;

/// Read or write pixel footprint declared by a draw task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum AccessRange {
    /// No memory access in this direction (e.g. a solid fill has no source read).
    #[default]
    None,
    /// Access is bounded to a known physical pixel rectangle.
    Rect(IRect),
    /// Unknown or unbounded access; treated as a full scheduling barrier.
    Unknown,
}

impl AccessRange {
    /// Returns `true` if this range acts as a barrier.
    #[inline]
    pub const fn is_unknown(self) -> bool {
        matches!(self, Self::Unknown)
    }

    /// Returns `true` if `self` and `other` may overlap.
    #[inline]
    pub const fn overlaps(self, other: Self) -> bool {
        match (self, other) {
            (Self::None, _) | (_, Self::None) => false,
            (Self::Unknown, _) | (_, Self::Unknown) => true,
            (Self::Rect(a), Self::Rect(b)) => !a.intersect(b).is_empty(),
        }
    }
}

/// Source-read and destination-write footprint of a single draw task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct DrawFootprint {
    pub read: AccessRange,
    pub write: AccessRange,
}

impl DrawFootprint {
    /// Creates a footprint with explicit read and write ranges.
    #[inline]
    pub const fn new(read: AccessRange, write: AccessRange) -> Self {
        Self { read, write }
    }

    /// Solid fill or clear writing only `dst`.
    #[inline]
    pub const fn write_only(dst: IRect) -> Self {
        Self {
            read: AccessRange::None,
            write: AccessRange::Rect(dst),
        }
    }

    /// Rectangular copy or blit reading `src` and writing `dst`.
    #[inline]
    pub const fn copy(src: IRect, dst: IRect) -> Self {
        Self {
            read: AccessRange::Rect(src),
            write: AccessRange::Rect(dst),
        }
    }

    /// Transparent blend reading and writing `dst`.
    #[inline]
    pub const fn read_modify_write(dst: IRect) -> Self {
        Self {
            read: AccessRange::Rect(dst),
            write: AccessRange::Rect(dst),
        }
    }

    /// Full barrier footprint for commands with unknown read/write bounds.
    #[inline]
    pub const fn barrier() -> Self {
        Self {
            read: AccessRange::Unknown,
            write: AccessRange::Unknown,
        }
    }

    /// Returns `true` if either read or write range is unknown.
    #[inline]
    pub const fn is_barrier(self) -> bool {
        self.read.is_unknown() || self.write.is_unknown()
    }

    /// Returns `true` if two tasks have a WAW, RAW, WAR, or barrier conflict.
    #[inline]
    pub const fn conflicts_with(self, other: Self) -> bool {
        if self.is_barrier() || other.is_barrier() {
            return true;
        }
        self.write.overlaps(other.write)
            || self.write.overlaps(other.read)
            || self.read.overlaps(other.write)
    }
}

/// Execution state of a slot inside [`DrawQueue`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum DrawState {
    Pending,
    Running,
}

struct DrawSlot<T> {
    id: u32,
    seq: u64,
    footprint: DrawFootprint,
    state: DrawState,
    payload: T,
}

/// Fixed-capacity (`N`) pending/running draw table with read/write conflict checking.
///
/// Zero heap allocation (`#![no_std]`). When full, [`Self::submit`] returns `Err(payload)`
/// so callers can synchronously execute or wait on running work without deadlocking.
pub struct DrawQueue<T, const N: usize> {
    slots: [Option<DrawSlot<T>>; N],
    next_id: u32,
    next_seq: u64,
}

impl<T, const N: usize> Default for DrawQueue<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T, const N: usize> DrawQueue<T, N> {
    /// Creates an empty draw queue with compile-time capacity `N`.
    pub const fn new() -> Self {
        Self {
            slots: [const { None }; N],
            next_id: 1,
            next_seq: 0,
        }
    }

    /// Fixed capacity `N`.
    #[inline]
    pub const fn capacity(&self) -> usize {
        N
    }

    /// Number of occupied slots (`Pending` + `Running`).
    pub fn len(&self) -> usize {
        self.slots.iter().filter(|s| s.is_some()).count()
    }

    /// Returns `true` if no tasks are pending or running.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns `true` if all `N` slots are occupied.
    #[inline]
    pub fn is_full(&self) -> bool {
        self.slots.iter().all(|s| s.is_some())
    }

    /// Number of tasks waiting to be dispatched.
    pub fn pending_count(&self) -> usize {
        self.slots
            .iter()
            .filter(|s| matches!(s, Some(slot) if slot.state == DrawState::Pending))
            .count()
    }

    /// Number of tasks currently marked `Running`.
    pub fn running_count(&self) -> usize {
        self.slots
            .iter()
            .filter(|s| matches!(s, Some(slot) if slot.state == DrawState::Running))
            .count()
    }

    /// Enqueues a new `Pending` task. Returns `Err(payload)` when the table is full.
    pub fn submit(&mut self, footprint: DrawFootprint, payload: T) -> Result<u32, T> {
        let Some(empty_idx) = self.slots.iter().position(|s| s.is_none()) else {
            return Err(payload);
        };
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        self.slots[empty_idx] = Some(DrawSlot {
            id,
            seq,
            footprint,
            state: DrawState::Pending,
            payload,
        });
        Ok(id)
    }

    /// Checks whether the slot at `cand_idx` can start without violating dependencies.
    fn is_slot_ready(&self, cand_idx: usize) -> bool {
        let Some(cand) = self.slots[cand_idx].as_ref() else {
            return false;
        };
        if cand.state != DrawState::Pending {
            return false;
        }
        for (idx, other) in self.slots.iter().enumerate() {
            if idx == cand_idx {
                continue;
            }
            let Some(other) = other.as_ref() else {
                continue;
            };
            let must_respect = other.state == DrawState::Running || other.seq < cand.seq;
            if must_respect && other.footprint.conflicts_with(cand.footprint) {
                return false;
            }
        }
        true
    }

    /// Marks the earliest conflict-free `Pending` task as `Running` and returns its id and payload.
    pub fn dispatch_next(&mut self) -> Option<(u32, &T)> {
        let mut best_idx: Option<usize> = None;
        let mut best_seq = u64::MAX;

        for idx in 0..N {
            let Some(slot) = self.slots[idx].as_ref() else {
                continue;
            };
            if slot.state == DrawState::Pending && slot.seq < best_seq && self.is_slot_ready(idx) {
                best_idx = Some(idx);
                best_seq = slot.seq;
            }
        }

        let idx = best_idx?;
        let slot = self.slots[idx].as_mut()?;
        slot.state = DrawState::Running;
        Some((slot.id, &slot.payload))
    }

    /// Marks the `Running` task with `id` as finished, freeing its slot and returning its payload.
    pub fn complete(&mut self, id: u32) -> Option<T> {
        let idx = self
            .slots
            .iter()
            .position(|s| matches!(s, Some(slot) if slot.id == id && slot.state == DrawState::Running))?;
        self.slots[idx].take().map(|slot| slot.payload)
    }

    /// Returns the id of the earliest `Running` task, useful when draining on a full queue.
    pub fn oldest_running_id(&self) -> Option<u32> {
        self.slots
            .iter()
            .filter_map(|s| s.as_ref())
            .filter(|slot| slot.state == DrawState::Running)
            .min_by_key(|slot| slot.seq)
            .map(|slot| slot.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Cmd {
        Copy { src: IRect, dst: IRect },
        Blend { dst: IRect, color: u8, alpha: u8 },
        Fill { dst: IRect, color: u8 },
    }

    fn exec_cmd(fb: &mut [u8], stride: usize, cmd: Cmd) {
        match cmd {
            Cmd::Copy { src, dst } => {
                let w = src.width() as usize;
                let h = src.height() as usize;
                // Snapshot row-by-row from source (assuming disjoint or non-overlapping in test).
                for y in 0..h {
                    for x in 0..w {
                        let s_idx = (src.y0 as usize + y) * stride + (src.x0 as usize + x);
                        let d_idx = (dst.y0 as usize + y) * stride + (dst.x0 as usize + x);
                        fb[d_idx] = fb[s_idx];
                    }
                }
            }
            Cmd::Blend { dst, color, alpha } => {
                for y in dst.y0..dst.y1 {
                    for x in dst.x0..dst.x1 {
                        let idx = (y as usize) * stride + (x as usize);
                        let inv = 255u16 - u16::from(alpha);
                        let out = (u16::from(color) * u16::from(alpha)
                            + u16::from(fb[idx]) * inv
                            + 127)
                            / 255;
                        fb[idx] = out as u8;
                    }
                }
            }
            Cmd::Fill { dst, color } => {
                for y in dst.y0..dst.y1 {
                    for x in dst.x0..dst.x1 {
                        let idx = (y as usize) * stride + (x as usize);
                        fb[idx] = color;
                    }
                }
            }
        }
    }

    #[test]
    fn deferred_copy_allows_disjoint_fill_and_blocks_conflicts() {
        let src = IRect::new(0, 0, 2, 2);
        let dst = IRect::new(4, 0, 2, 2);
        let far = IRect::new(0, 4, 2, 2);

        let commands = [
            (DrawFootprint::copy(src, dst), Cmd::Copy { src, dst }),
            (
                DrawFootprint::read_modify_write(dst),
                Cmd::Blend {
                    dst,
                    color: 200,
                    alpha: 128,
                },
            ),
            (
                DrawFootprint::write_only(src),
                Cmd::Fill {
                    dst: src,
                    color: 10,
                },
            ),
            (
                DrawFootprint::write_only(far),
                Cmd::Fill {
                    dst: far,
                    color: 99,
                },
            ),
        ];

        // Serial reference framebuffer (8x8).
        let mut serial_fb = [0u8; 64];
        for y in 0..8u8 {
            for x in 0..8u8 {
                serial_fb[(y * 8 + x) as usize] = x + y * 8;
            }
        }
        let mut async_fb = serial_fb;

        for &(_, cmd) in &commands {
            exec_cmd(&mut serial_fb, 8, cmd);
        }

        let mut q: DrawQueue<Cmd, 4> = DrawQueue::new();
        for &(fp, cmd) in &commands {
            assert!(q.submit(fp, cmd).is_ok());
        }

        // Dispatch 1: deferred Copy starts running.
        let (copy_id, copy_cmd) = q.dispatch_next().expect("copy should dispatch");
        assert!(matches!(copy_cmd, Cmd::Copy { .. }));

        // Dispatch 2: Blend (WAW on dst) and Overwrite (WAR on src) must wait;
        // distant Fill MUST be allowed to overtake the busy Copy.
        let (far_id, far_cmd) = q.dispatch_next().expect("distant fill should overtake");
        assert!(matches!(far_cmd, Cmd::Fill { dst: r, .. } if *r == far));
        exec_cmd(&mut async_fb, 8, *far_cmd);

        // No other task can run while Copy is still busy.
        assert!(q.dispatch_next().is_none());

        // Complete distant fill and then the deferred copy.
        assert!(q.complete(far_id).is_some());
        let completed_copy = q.complete(copy_id).expect("copy completes");
        exec_cmd(&mut async_fb, 8, completed_copy);

        // Drain remaining dependent tasks.
        while let Some((id, cmd)) = q.dispatch_next() {
            let cmd = *cmd;
            exec_cmd(&mut async_fb, 8, cmd);
            assert!(q.complete(id).is_some());
        }

        assert!(q.is_empty());
        assert_eq!(async_fb, serial_fb);
    }

    #[test]
    fn unknown_footprint_acts_as_full_barrier() {
        let a = IRect::new(0, 0, 2, 2);
        let b = IRect::new(6, 6, 2, 2);
        let mut q: DrawQueue<u8, 4> = DrawQueue::new();

        q.submit(DrawFootprint::write_only(a), 1).unwrap();
        q.submit(DrawFootprint::barrier(), 2).unwrap();
        q.submit(DrawFootprint::write_only(b), 3).unwrap();

        let (id1, _) = q.dispatch_next().unwrap();
        // Barrier cannot run while task 1 is running, and task 3 cannot jump over barrier.
        assert!(q.dispatch_next().is_none());

        q.complete(id1).unwrap();
        let (id2, payload2) = q.dispatch_next().unwrap();
        assert_eq!(*payload2, 2);
        // Task 3 cannot run while barrier is running.
        assert!(q.dispatch_next().is_none());

        q.complete(id2).unwrap();
        let (id3, payload3) = q.dispatch_next().unwrap();
        assert_eq!(*payload3, 3);
        q.complete(id3).unwrap();
        assert!(q.is_empty());
    }

    #[test]
    fn queue_full_falls_back_without_deadlock() {
        let a = IRect::new(0, 0, 2, 2);
        let b = IRect::new(4, 0, 2, 2);
        let c = IRect::new(0, 4, 2, 2);

        let mut q: DrawQueue<u8, 2> = DrawQueue::new();
        assert!(q.submit(DrawFootprint::write_only(a), 1).is_ok());
        assert!(q.submit(DrawFootprint::write_only(b), 2).is_ok());
        assert!(q.is_full());

        // Third submit fails and returns the payload for caller fallback.
        let rejected = q.submit(DrawFootprint::write_only(c), 3);
        assert_eq!(rejected, Err(3));

        // Drain running/ready tasks and re-submit succeeds with no deadlock.
        let (id1, _) = q.dispatch_next().unwrap();
        assert!(q.complete(id1).is_some());
        assert!(q.submit(DrawFootprint::write_only(c), 3).is_ok());

        while let Some((id, _)) = q.dispatch_next() {
            q.complete(id).unwrap();
        }
        assert!(q.is_empty());
    }

    #[test]
    fn read_after_read_does_not_conflict() {
        let src = IRect::new(0, 0, 2, 2);
        let dst1 = IRect::new(4, 0, 2, 2);
        let dst2 = IRect::new(8, 0, 2, 2);

        let mut q: DrawQueue<u8, 2> = DrawQueue::new();
        q.submit(DrawFootprint::copy(src, dst1), 1).unwrap();
        q.submit(DrawFootprint::copy(src, dst2), 2).unwrap();

        let (id1, _) = q.dispatch_next().unwrap();
        let (id2, _) = q.dispatch_next().unwrap();
        assert_eq!(q.running_count(), 2);

        q.complete(id1).unwrap();
        q.complete(id2).unwrap();
        assert!(q.is_empty());
    }
}
