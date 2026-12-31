//! Zero-heap, `#![no_std]` filter and stable-sort model projection backed by a
//! caller-allocated index table.

use core::cmp::Ordering;

/// Error returned when a model projection cannot fit all matching source rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ProjectionError {
    /// The caller-allocated index buffer is smaller than the number of matching rows.
    /// The previous projection contents remain unchanged.
    CapacityExceeded {
        /// Number of source rows that matched the filter.
        needed: usize,
        /// Capacity of the caller-allocated index buffer.
        capacity: usize,
    },
}

/// Filter and stable-sort projection over a slice-backed source model.
///
/// The projection stores only source row indices inside a caller-allocated
/// `&mut [usize]` buffer so the source model is never reordered or copied.
pub struct ModelProjection<'a> {
    indices: &'a mut [usize],
    len: usize,
}

impl<'a> ModelProjection<'a> {
    /// Creates an empty projection backed by `indices`.
    #[inline]
    pub fn new(indices: &'a mut [usize]) -> Self {
        Self { indices, len: 0 }
    }

    /// Maximum number of projected rows this buffer can hold.
    #[inline]
    pub fn capacity(&self) -> usize {
        self.indices.len()
    }

    /// Number of currently projected rows.
    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when the projection contains no rows.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Clears the projection without modifying the source model.
    #[inline]
    pub fn clear(&mut self) {
        self.len = 0;
    }

    /// Returns the active slice of source row indices in view order.
    #[inline]
    pub fn view_indices(&self) -> &[usize] {
        &self.indices[..self.len]
    }

    /// Maps a `view_row` index to its original index in the source model.
    #[inline]
    pub fn source_index(&self, view_row: usize) -> Option<usize> {
        self.view_indices().get(view_row).copied()
    }

    /// Maps a `source_index` back to its current `view_row` position, if visible.
    #[inline]
    pub fn view_row(&self, source_index: usize) -> Option<usize> {
        self.view_indices().iter().position(|&idx| idx == source_index)
    }

    /// Borrows the source row backing `view_row`.
    #[inline]
    pub fn get<'s, T>(&self, source: &'s [T], view_row: usize) -> Option<&'s T> {
        let src_idx = self.source_index(view_row)?;
        source.get(src_idx)
    }

    /// Mutably borrows the source row backing `view_row` so edits write back
    /// directly to the source model without losing row identity.
    #[inline]
    pub fn get_mut<'s, T>(&self, source: &'s mut [T], view_row: usize) -> Option<&'s mut T> {
        let src_idx = self.source_index(view_row)?;
        source.get_mut(src_idx)
    }

    /// Rebuilds the projection by filtering `source` with `filter` and stably
    /// sorting matching rows with `cmp`.
    ///
    /// Equal rows preserve their original source index order. If the number of
    /// matching rows exceeds `self.capacity()`, returns
    /// [`ProjectionError::CapacityExceeded`] without mutating the existing
    /// projection.
    pub fn rebuild<T, F, C>(
        &mut self,
        source: &[T],
        mut filter: F,
        mut cmp: C,
    ) -> Result<usize, ProjectionError>
    where
        F: FnMut(&T) -> bool,
        C: FnMut(&T, &T) -> Ordering,
    {
        let mut needed = 0usize;
        for item in source {
            if filter(item) {
                needed += 1;
            }
        }

        let capacity = self.indices.len();
        if needed > capacity {
            return Err(ProjectionError::CapacityExceeded { needed, capacity });
        }

        let mut write = 0usize;
        for (src_idx, item) in source.iter().enumerate() {
            if filter(item) {
                self.indices[write] = src_idx;
                write += 1;
            }
        }

        // Stable insertion sort: zero-heap, O(n) on already-sorted data, and
        // explicitly breaks ties by original source index.
        for i in 1..write {
            let key_idx = self.indices[i];
            let mut j = i;
            while j > 0 {
                let prev_idx = self.indices[j - 1];
                let ord = cmp(&source[prev_idx], &source[key_idx])
                    .then_with(|| prev_idx.cmp(&key_idx));
                if ord == Ordering::Greater {
                    self.indices[j] = prev_idx;
                    j -= 1;
                } else {
                    break;
                }
            }
            self.indices[j] = key_idx;
        }

        self.len = write;
        Ok(write)
    }

    /// Rebuilds the projection using only `filter`, preserving source order.
    pub fn rebuild_filter<T, F>(&mut self, source: &[T], filter: F) -> Result<usize, ProjectionError>
    where
        F: FnMut(&T) -> bool,
    {
        self.rebuild(source, filter, |_, _| Ordering::Equal)
    }

    /// Rebuilds the projection with all rows stably sorted by `cmp`.
    pub fn rebuild_sort<T, C>(&mut self, source: &[T], cmp: C) -> Result<usize, ProjectionError>
    where
        C: FnMut(&T, &T) -> Ordering,
    {
        self.rebuild(source, |_| true, cmp)
    }

    /// Rebuilds an identity projection over `0..source_len`.
    pub fn rebuild_unsorted(&mut self, source_len: usize) -> Result<usize, ProjectionError> {
        let capacity = self.indices.len();
        if source_len > capacity {
            return Err(ProjectionError::CapacityExceeded {
                needed: source_len,
                capacity,
            });
        }
        for (i, slot) in self.indices.iter_mut().enumerate().take(source_len) {
            *slot = i;
        }
        self.len = source_len;
        Ok(source_len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct Row {
        id: u16,
        priority: u8,
        active: bool,
    }

    fn sample_rows() -> [Row; 6] {
        [
            Row { id: 10, priority: 2, active: true },
            Row { id: 20, priority: 1, active: true },
            Row { id: 30, priority: 2, active: false },
            Row { id: 40, priority: 1, active: true },
            Row { id: 50, priority: 2, active: true },
            Row { id: 60, priority: 0, active: false },
        ]
    }

    #[test]
    fn stable_sort_preserves_source_order_on_ties() {
        let rows = sample_rows();
        let mut buf = [0usize; 6];
        let mut proj = ModelProjection::new(&mut buf);

        let count = proj
            .rebuild_sort(&rows, |a, b| a.priority.cmp(&b.priority))
            .unwrap();
        assert_eq!(count, 6);
        assert_eq!(proj.view_indices(), &[5, 1, 3, 0, 2, 4]);

        let ids: [u16; 6] = core::array::from_fn(|i| proj.get(&rows, i).unwrap().id);
        assert_eq!(ids, [60, 20, 40, 10, 30, 50]);
    }

    #[test]
    fn toggle_filter_repeatedly_preserves_row_identity() {
        let rows = sample_rows();
        let mut buf = [0usize; 6];
        let mut proj = ModelProjection::new(&mut buf);

        proj.rebuild(&rows, |r| r.active, |a, b| a.priority.cmp(&b.priority))
            .unwrap();
        assert_eq!(proj.view_indices(), &[1, 3, 0, 4]);
        assert_eq!(proj.source_index(2), Some(0));
        assert_eq!(proj.view_row(0), Some(2));
        assert_eq!(proj.view_row(2), None);

        // Switch filter to inactive rows
        proj.rebuild(&rows, |r| !r.active, |a, b| a.priority.cmp(&b.priority))
            .unwrap();
        assert_eq!(proj.view_indices(), &[5, 2]);
        assert_eq!(proj.source_index(0), Some(5));
        assert_eq!(proj.source_index(1), Some(2));

        // Switch back to all rows
        proj.rebuild_filter(&rows, |_| true).unwrap();
        assert_eq!(proj.view_indices(), &[0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn edit_projected_row_writes_back_to_source() {
        let mut rows = sample_rows();
        let mut buf = [0usize; 6];
        let mut proj = ModelProjection::new(&mut buf);

        proj.rebuild(&rows, |r| r.active, |a, b| a.priority.cmp(&b.priority))
            .unwrap();
        // Projected row 2 corresponds to source index 0 (id=10, priority=2).
        assert_eq!(proj.source_index(2), Some(0));
        proj.get_mut(&mut rows, 2).unwrap().priority = 9;
        assert_eq!(rows[0].priority, 9);
        assert_eq!(rows[0].id, 10);
    }

    #[test]
    fn capacity_exceeded_keeps_previous_projection_intact() {
        let rows = sample_rows();
        let mut buf = [0usize; 3];
        let mut proj = ModelProjection::new(&mut buf);

        // First build succeeds with 2 matching rows.
        proj.rebuild(&rows, |r| !r.active, |a, b| a.priority.cmp(&b.priority))
            .unwrap();
        assert_eq!(proj.view_indices(), &[5, 2]);

        // Second build needs 4 rows > capacity 3 -> error, old projection unchanged.
        let err = proj
            .rebuild(&rows, |r| r.active, |a, b| a.priority.cmp(&b.priority))
            .unwrap_err();
        assert_eq!(
            err,
            ProjectionError::CapacityExceeded {
                needed: 4,
                capacity: 3
            }
        );
        assert_eq!(proj.len(), 2);
        assert_eq!(proj.view_indices(), &[5, 2]);

        // Unsorted overflow also preserves previous projection.
        let err2 = proj.rebuild_unsorted(rows.len()).unwrap_err();
        assert_eq!(
            err2,
            ProjectionError::CapacityExceeded {
                needed: 6,
                capacity: 3
            }
        );
        assert_eq!(proj.view_indices(), &[5, 2]);
    }
}
