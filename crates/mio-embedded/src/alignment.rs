//! Fixed-capacity named alignment lines for custom parent-child layout coordination.
//!
//! Beyond text baselines, child widgets (charts, gauges, waveforms) can expose arbitrary
//! named alignment lines in child-local coordinates so parent containers can align them
//! and external annotations without inspecting child geometry.

use crate::IRect;
use crate::motion::Q16_ONE;

/// Default maximum number of alignment lines carried by a single node.
pub const DEFAULT_ALIGNMENT_LINE_CAP: usize = 8;

/// Identifier for a named alignment line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct AlignmentLineKey(pub u32);

impl AlignmentLineKey {
    /// Built-in key for a text widget's first baseline.
    pub const FIRST_BASELINE: Self = Self::from_name("first_baseline");
    /// Built-in key for a text widget's last baseline.
    pub const LAST_BASELINE: Self = Self::from_name("last_baseline");
    /// Built-in key for a chart or gauge zero line.
    pub const ZERO_LINE: Self = Self::from_name("zero_line");
    /// Built-in key for a waveform or meter threshold line.
    pub const THRESHOLD: Self = Self::from_name("threshold");

    /// Creates a key from a raw numeric ID.
    #[inline]
    pub const fn new(id: u32) -> Self {
        Self(id)
    }

    /// Creates a stable key from a name using FNV-1a 32-bit hashing.
    #[inline]
    pub const fn from_name(name: &str) -> Self {
        let bytes = name.as_bytes();
        let mut hash: u32 = 0x811c_9dc5;
        let mut i = 0;
        while i < bytes.len() {
            hash ^= bytes[i] as u32;
            hash = hash.wrapping_mul(0x0100_0193);
            i += 1;
        }
        Self(hash)
    }
}

/// Orientation of an alignment line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum AlignmentAxis {
    /// Horizontal line whose coordinate is a Y offset in physical pixels.
    Horizontal,
    /// Vertical line whose coordinate is an X offset in physical pixels.
    Vertical,
}

/// A single named alignment line with a signed physical-pixel offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct AlignmentLine {
    pub key: AlignmentLineKey,
    pub axis: AlignmentAxis,
    pub offset: i32,
}

impl AlignmentLine {
    /// Creates a horizontal (Y-offset) alignment line.
    #[inline]
    pub const fn horizontal(key: AlignmentLineKey, y: i32) -> Self {
        Self {
            key,
            axis: AlignmentAxis::Horizontal,
            offset: y,
        }
    }

    /// Creates a vertical (X-offset) alignment line.
    #[inline]
    pub const fn vertical(key: AlignmentLineKey, x: i32) -> Self {
        Self {
            key,
            axis: AlignmentAxis::Vertical,
            offset: x,
        }
    }
}

/// Rule for resolving duplicate `(key, axis)` entries when merging nested containers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum MergePolicy {
    /// Keep the already-recorded alignment line if a duplicate is encountered.
    FirstWins,
    /// Overwrite the existing alignment line with the newly merged one.
    LastWins,
}

/// Fixed-capacity, zero-heap collection of custom alignment lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlignmentLines<const N: usize = DEFAULT_ALIGNMENT_LINE_CAP> {
    items: [Option<AlignmentLine>; N],
    len: usize,
}

impl<const N: usize> Default for AlignmentLines<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> AlignmentLines<N> {
    /// Creates an empty collection.
    #[inline]
    pub const fn new() -> Self {
        Self {
            items: [None; N],
            len: 0,
        }
    }

    /// Number of stored alignment lines.
    #[inline]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` if no alignment lines are stored.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Inserts or updates an alignment line.
    ///
    /// Returns `false` if the collection is full and the `(key, axis)` is not already present.
    pub fn insert(&mut self, line: AlignmentLine) -> bool {
        let mut i = 0;
        while i < self.len {
            if let Some(existing) = self.items[i]
                && existing.key == line.key
                && existing.axis == line.axis
            {
                self.items[i] = Some(line);
                return true;
            }
            i += 1;
        }
        if self.len >= N {
            return false;
        }
        self.items[self.len] = Some(line);
        self.len += 1;
        true
    }

    /// Looks up the offset of a `(key, axis)` alignment line.
    pub fn get(&self, key: AlignmentLineKey, axis: AlignmentAxis) -> Option<i32> {
        let mut i = 0;
        while i < self.len {
            if let Some(line) = self.items[i]
                && line.key == key
                && line.axis == axis
            {
                return Some(line.offset);
            }
            i += 1;
        }
        None
    }

    /// Looks up a horizontal (Y) alignment line by key.
    #[inline]
    pub fn get_horizontal(&self, key: AlignmentLineKey) -> Option<i32> {
        self.get(key, AlignmentAxis::Horizontal)
    }

    /// Looks up a vertical (X) alignment line by key.
    #[inline]
    pub fn get_vertical(&self, key: AlignmentLineKey) -> Option<i32> {
        self.get(key, AlignmentAxis::Vertical)
    }

    /// Returns an iterator over all stored alignment lines.
    pub fn iter(&self) -> impl Iterator<Item = AlignmentLine> + '_ {
        self.items[..self.len].iter().filter_map(|opt| *opt)
    }

    /// Translates all stored lines into parent coordinates by `(dx, dy)`.
    pub fn translated(&self, dx: i32, dy: i32) -> Self {
        let mut out = Self::new();
        for line in self.iter() {
            let offset = match line.axis {
                AlignmentAxis::Horizontal => line.offset.saturating_add(dy),
                AlignmentAxis::Vertical => line.offset.saturating_add(dx),
            };
            let _ = out.insert(AlignmentLine {
                key: line.key,
                axis: line.axis,
                offset,
            });
        }
        out
    }

    /// Scales all stored lines by Q16.16 factors `(scale_x_q16, scale_y_q16)` with rounding.
    pub fn scaled_q16(&self, scale_x_q16: i32, scale_y_q16: i32) -> Self {
        let mut out = Self::new();
        for line in self.iter() {
            let scale = match line.axis {
                AlignmentAxis::Horizontal => scale_y_q16,
                AlignmentAxis::Vertical => scale_x_q16,
            };
            let offset = mul_q16_round(line.offset, scale);
            let _ = out.insert(AlignmentLine {
                key: line.key,
                axis: line.axis,
                offset,
            });
        }
        out
    }

    /// Retains only alignment lines whose coordinates fall within `clip` (inclusive bounds).
    pub fn clipped_to(&self, clip: IRect) -> Self {
        if clip.is_empty() {
            return Self::new();
        }
        let mut out = Self::new();
        for line in self.iter() {
            let inside = match line.axis {
                AlignmentAxis::Horizontal => line.offset >= clip.y0 && line.offset <= clip.y1,
                AlignmentAxis::Vertical => line.offset >= clip.x0 && line.offset <= clip.x1,
            };
            if inside {
                let _ = out.insert(line);
            }
        }
        out
    }

    /// Merges alignment lines from a child translated by `(dx, dy)` using `policy`.
    ///
    /// Returns the number of lines inserted or overwritten.
    pub fn merge_from<const M: usize>(
        &mut self,
        child: &AlignmentLines<M>,
        dx: i32,
        dy: i32,
        policy: MergePolicy,
    ) -> usize {
        let mut merged = 0;
        for line in child.iter() {
            let offset = match line.axis {
                AlignmentAxis::Horizontal => line.offset.saturating_add(dy),
                AlignmentAxis::Vertical => line.offset.saturating_add(dx),
            };
            let exists = self.get(line.key, line.axis).is_some();
            if exists && policy == MergePolicy::FirstWins {
                continue;
            }
            if self.insert(AlignmentLine {
                key: line.key,
                axis: line.axis,
                offset,
            }) {
                merged += 1;
            }
        }
        merged
    }
}

/// Computes the placement offset needed to align `child_line` to `target_line`.
///
/// When `child_line` is `None` (the child does not expose the requested line), returns `0`.
#[inline]
pub const fn align_offset(target_line: i32, child_line: Option<i32>) -> i32 {
    match child_line {
        Some(line) => target_line.saturating_sub(line),
        None => 0,
    }
}

/// Aligns a slice of sibling `AlignmentLines` onto a shared reference coordinate.
///
/// The target coordinate is the maximum offset among children exposing `(key, axis)`.
/// For each child exposing the line, `out[i]` is set so that `out[i] + child_line == target`.
/// Children missing the line receive `fallback_offset`.
///
/// Returns `Some(target)` if at least one child exposes the line, or `None` otherwise.
pub fn align_children_to_line<const N: usize>(
    children: &[AlignmentLines<N>],
    key: AlignmentLineKey,
    axis: AlignmentAxis,
    fallback_offset: i32,
    out: &mut [i32],
) -> Option<i32> {
    let count = children.len().min(out.len());
    let mut target: Option<i32> = None;

    for child in &children[..count] {
        if let Some(line) = child.get(key, axis) {
            target = Some(match target {
                Some(current) => current.max(line),
                None => line,
            });
        }
    }

    let target_line = target?;
    for (child, slot) in children[..count].iter().zip(out[..count].iter_mut()) {
        *slot = match child.get(key, axis) {
            Some(line) => target_line.saturating_sub(line),
            None => fallback_offset,
        };
    }

    Some(target_line)
}

#[inline]
const fn mul_q16_round(value: i32, scale_q16: i32) -> i32 {
    let prod = (value as i64).saturating_mul(scale_q16 as i64);
    let half = (Q16_ONE as i64) / 2;
    let rounded = if prod >= 0 {
        prod.saturating_add(half) / (Q16_ONE as i64)
    } else {
        prod.saturating_sub(half) / (Q16_ONE as i64)
    };
    if rounded > i32::MAX as i64 {
        i32::MAX
    } else if rounded < i32::MIN as i64 {
        i32::MIN
    } else {
        rounded as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_curves_and_label_share_zero_line() {
        let mut curve_tall = AlignmentLines::<4>::new();
        assert!(curve_tall.insert(AlignmentLine::horizontal(AlignmentLineKey::ZERO_LINE, 40)));

        let mut curve_short = AlignmentLines::<4>::new();
        assert!(curve_short.insert(AlignmentLine::horizontal(AlignmentLineKey::ZERO_LINE, 18)));

        let mut threshold_label = AlignmentLines::<4>::new();
        assert!(threshold_label.insert(AlignmentLine::horizontal(AlignmentLineKey::ZERO_LINE, 6)));

        let mut offsets = [0i32; 3];
        let target = align_children_to_line(
            &[curve_tall, curve_short, threshold_label],
            AlignmentLineKey::ZERO_LINE,
            AlignmentAxis::Horizontal,
            0,
            &mut offsets,
        );
        assert_eq!(target, Some(40));
        assert_eq!(offsets, [0, 22, 34]);

        let y_tall = offsets[0] + curve_tall.get_horizontal(AlignmentLineKey::ZERO_LINE).unwrap();
        let y_short = offsets[1] + curve_short.get_horizontal(AlignmentLineKey::ZERO_LINE).unwrap();
        let y_label =
            offsets[2] + threshold_label.get_horizontal(AlignmentLineKey::ZERO_LINE).unwrap();
        assert!((y_tall - y_short).abs() <= 1);
        assert!((y_tall - y_label).abs() <= 1);
        assert_eq!(y_tall, 40);
    }

    #[test]
    fn negative_offset_and_missing_line() {
        let mut with_neg = AlignmentLines::<4>::new();
        assert!(with_neg.insert(AlignmentLine::horizontal(AlignmentLineKey::THRESHOLD, -12)));

        let missing = AlignmentLines::<4>::new();

        let mut offsets = [0i32; 2];
        let target = align_children_to_line(
            &[with_neg, missing],
            AlignmentLineKey::THRESHOLD,
            AlignmentAxis::Horizontal,
            5,
            &mut offsets,
        );
        assert_eq!(target, Some(-12));
        assert_eq!(offsets, [0, 5]);
        assert_eq!(align_offset(10, missing.get_horizontal(AlignmentLineKey::THRESHOLD)), 0);
        assert_eq!(align_offset(10, with_neg.get_horizontal(AlignmentLineKey::THRESHOLD)), 22);
    }

    #[test]
    fn parent_clipping_drops_out_of_bounds_lines() {
        let mut lines = AlignmentLines::<4>::new();
        assert!(lines.insert(AlignmentLine::horizontal(AlignmentLineKey::ZERO_LINE, 50)));
        assert!(lines.insert(AlignmentLine::horizontal(AlignmentLineKey::THRESHOLD, 120)));
        assert!(lines.insert(AlignmentLine::vertical(AlignmentLineKey::from_name("x_peak"), -4)));

        let clipped = lines.clipped_to(IRect::new(0, 0, 100, 80));
        assert_eq!(clipped.get_horizontal(AlignmentLineKey::ZERO_LINE), Some(50));
        assert_eq!(clipped.get_horizontal(AlignmentLineKey::THRESHOLD), None);
        assert_eq!(clipped.get_vertical(AlignmentLineKey::from_name("x_peak")), None);
        assert_eq!(clipped.len(), 1);
    }

    #[test]
    fn container_scaling_q16_rounds_within_one_pixel() {
        let mut lines = AlignmentLines::<4>::new();
        assert!(lines.insert(AlignmentLine::horizontal(AlignmentLineKey::ZERO_LINE, 25)));
        assert!(lines.insert(AlignmentLine::horizontal(AlignmentLineKey::THRESHOLD, -10)));

        // 1.5x vertical scale
        let one = Q16_ONE as i32;
        let scaled = lines.scaled_q16(one, one + one / 2);
        assert_eq!(scaled.get_horizontal(AlignmentLineKey::ZERO_LINE), Some(38)); // 37.5 -> 38
        assert_eq!(scaled.get_horizontal(AlignmentLineKey::THRESHOLD), Some(-15));
    }

    #[test]
    fn nested_merge_respects_first_and_last_wins() {
        let mut parent = AlignmentLines::<4>::new();
        assert!(parent.insert(AlignmentLine::horizontal(AlignmentLineKey::ZERO_LINE, 10)));

        let mut child = AlignmentLines::<4>::new();
        assert!(child.insert(AlignmentLine::horizontal(AlignmentLineKey::ZERO_LINE, 20)));
        assert!(child.insert(AlignmentLine::horizontal(AlignmentLineKey::THRESHOLD, 30)));

        let mut first = parent;
        let n1 = first.merge_from(&child, 0, 5, MergePolicy::FirstWins);
        assert_eq!(n1, 1);
        assert_eq!(first.get_horizontal(AlignmentLineKey::ZERO_LINE), Some(10));
        assert_eq!(first.get_horizontal(AlignmentLineKey::THRESHOLD), Some(35));

        let mut last = parent;
        let n2 = last.merge_from(&child, 0, 5, MergePolicy::LastWins);
        assert_eq!(n2, 2);
        assert_eq!(last.get_horizontal(AlignmentLineKey::ZERO_LINE), Some(25));
        assert_eq!(last.get_horizontal(AlignmentLineKey::THRESHOLD), Some(35));
    }
}
